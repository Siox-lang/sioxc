//! Items stand above what uses them, as declarations do in VHDL: a module's
//! constants, functions, types, traits, entities, attributes and imports, and
//! the constants and functions of an `impl`. The names come from the walk of
//! [`locals`](crate::syntax::locals), which knows what a local answers to.
//!
//! - A module is visible as a whole in the modules that import it, and modules
//!   may import each other: only the order within one counts.
//! - An item may name itself. Functions that call each other need a **forward
//!   declaration**, `fn f(x: integer) -> integer;`, with the body further down
//!   in the module or `impl`. It is taken out here: later passes see the body.
//! - The functions of `impl Trait for T` and a trait's own are declared by the
//!   trait, so they may call each other in any order.
//! - What a macro expands to stands where it was called.
//! - Code that uses an operator or a method of another block is not checked
//!   here: what it means depends on types.

use crate::diag::{
    codes, Applicability, Diagnostic, DiagnosticSink, Severity, Span, SuggestionEdit,
};
use crate::syntax::ast::*;
use crate::syntax::pretty;
use std::collections::{HashMap, HashSet};

/// How a use above the declaration is reported.
const USE_ABOVE: Severity = Severity::Error;

pub(super) const DECLARE_ABOVE: &str = "declare it above: an item is known below its declaration";

/// The report of `name`, used at `at` above its declaration.
pub(super) fn unknown(what: &str, name: &str, at: Span, declared: Span) -> Diagnostic {
    let mut error = Diagnostic::error(format!("unknown {what} `{name}`"))
        .with_code(codes::UNKNOWN_NAME)
        .at(at)
        .label(declared, "declared here, below its use");
    error.severity = USE_ABOVE;
    error
}

/// What a path is read as.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Value,
    Call,
    Type,
}

/// What is declared, in the words of a diagnostic.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Constant,
    Function,
    Type,
    Trait,
    Attribute,
    Import,
}

/// A place in a module: an item, and a member of it if that is an `impl`.
type Place = (usize, Option<usize>);

struct Declared {
    name: String,
    kind: Kind,
    place: Place,
    /// Of the name, and of the whole declaration.
    span: Span,
    whole: Span,
    /// A function's signature ends here.
    signature: Option<u32>,
}

struct Mention {
    span: Span,
    declared: usize,
    place: Place,
    in_signature: bool,
}

/// The declarations of a module and what names them.
#[derive(Default)]
pub(super) struct Order {
    module: Vec<String>,
    declared: Vec<Declared>,
    items: HashMap<String, usize>,
    attributes: HashMap<String, usize>,
    members: HashMap<(usize, String), usize>,
    /// The type of each `impl`.
    targets: HashMap<usize, String>,
    /// Each type's functions in any `impl` of the module.
    methods: HashSet<(String, String)>,
    /// The fields and ports of the types that have an `impl` here.
    fields: HashSet<(String, String)>,
    /// The extent of each item, and of each member of an `impl`.
    extents: HashMap<Place, Span>,
    mentions: Vec<Mention>,
    pub(super) place: Place,
    pub(super) in_signature: bool,
}

fn head(ty: &Type) -> Option<&str> {
    match ty {
        Type::Path(path) => path.segments.last().map(|it| it.text.as_str()),
        Type::Indexed { base, .. } | Type::Generic { base, .. } => head(base),
        _ => None,
    }
}

fn texts(path: &[Ident]) -> Vec<String> {
    path.iter().map(|it| it.text.clone()).collect()
}

impl Order {
    /// The declarations of `modules[at]`.
    pub(super) fn of(modules: &[Module], at: usize) -> Self {
        let module = &modules[at];
        let mut order = Order {
            module: texts(&module.path.segments),
            ..Order::default()
        };
        for (at, item) in module.items.iter().enumerate() {
            order.item(at, item, modules);
        }
        let targets: HashSet<&String> = order.targets.values().collect();
        for item in modules.iter().flat_map(|module| &module.items) {
            let (name, fields): (_, Vec<&Ident>) = match item {
                Item::Entity(it) => (&it.name, it.ports.iter().map(|it| &it.name).collect()),
                Item::Struct(it) => (&it.name, it.fields.iter().map(|it| &it.name).collect()),
                _ => continue,
            };
            if targets.contains(&name.text) {
                let fields = fields.iter().map(|it| (name.text.clone(), it.text.clone()));
                order.fields.extend(fields);
            }
        }
        order
    }

    fn declare(&mut self, name: &Ident, kind: Kind, place: Place, whole: Span) -> usize {
        self.declared.push(Declared {
            name: name.text.clone(),
            kind,
            place,
            span: name.span,
            whole,
            signature: None,
        });
        self.declared.len() - 1
    }

    fn function(&mut self, function: &FnDecl, place: Place) -> usize {
        let at = self.declare(&function.name, Kind::Function, place, function.span);
        self.declared[at].signature = function.body.as_ref().map(|body| body.span.start);
        at
    }

    fn item(&mut self, at: usize, item: &Item, modules: &[Module]) {
        let place = (at, None);
        let whole = pretty::item_span(item);
        self.extents.insert(place, whole);
        let (name, kind) = match item {
            Item::Const(it) => (&it.name, Kind::Constant),
            Item::Struct(it) => (&it.name, Kind::Type),
            Item::View(it) => (&it.name, Kind::Type),
            Item::Enum(it) => (&it.name, Kind::Type),
            Item::Entity(it) => (&it.name, Kind::Type),
            Item::Trait(it) => (&it.name, Kind::Trait),
            Item::Fn(it) => {
                let declared = self.function(it, place);
                self.items.entry(it.name.text.clone()).or_insert(declared);
                return;
            }
            Item::ExternBlock { fns, .. } => {
                for function in fns {
                    let declared = self.declare(&function.name, Kind::Function, place, whole);
                    let name = function.name.text.clone();
                    self.items.entry(name).or_insert(declared);
                }
                return;
            }
            Item::AttrDecl(it) => {
                let declared = self.declare(&it.name, Kind::Attribute, place, whole);
                self.attributes.insert(it.name.text.clone(), declared);
                return;
            }
            Item::Using(it) => match &it.kind {
                UsingKind::Alias { name, .. } => (name, Kind::Type),
                UsingKind::Import { base, names } => {
                    return self.imports(at, whole, base, names, modules);
                }
            },
            Item::Impl(it) => return self.implementation(at, it),
            Item::AttrBinding(_) | Item::Macro(_) | Item::MacroCall { .. } => return,
        };
        let declared = self.declare(name, kind, place, whole);
        self.items.entry(name.text.clone()).or_insert(declared);
    }

    fn imports(
        &mut self,
        at: usize,
        whole: Span,
        base: &Path,
        names: &[ImportName],
        modules: &[Module],
    ) {
        for leaf in names.iter().filter(|leaf| !leaf.expanded) {
            let here = self.module.join("::");
            let mut path = texts(&base.segments);
            path.extend(texts(&leaf.via));
            let path = crate::syntax::item_names::absolute(&path, &here);
            if !leaf.glob {
                let mut name = leaf.binding().clone();
                if name.text == "self" {
                    name.text = path.last().cloned().unwrap_or_default();
                }
                let declared = self.declare(&name, Kind::Import, (at, None), whole);
                self.items.entry(name.text).or_insert(declared);
                continue;
            }
            // A name that something above offers as well is known there.
            let mut known = HashSet::new();
            for prelude in ["core::prelude", "std::prelude"] {
                exports(modules, &texts_of(prelude), 0, &mut known);
            }
            let mut offered = HashSet::new();
            exports(modules, &path, 0, &mut offered);
            for text in offered.difference(&known) {
                let name = Ident {
                    text: text.clone(),
                    span: leaf.name.span,
                };
                let declared = self.declare(&name, Kind::Import, (at, None), whole);
                self.items.entry(name.text).or_insert(declared);
            }
        }
    }

    fn implementation(&mut self, at: usize, implementation: &ImplDecl) {
        let target = head(&implementation.target).unwrap_or_default().to_string();
        for (index, member) in implementation.items.iter().enumerate() {
            let place = (at, Some(index));
            self.extents.insert(place, pretty::impl_item_span(member));
            let (name, declared) = match member {
                ImplItem::Const(it) => (
                    &it.name,
                    self.declare(&it.name, Kind::Constant, place, it.span),
                ),
                ImplItem::Fn(it) => {
                    self.methods.insert((target.clone(), it.name.text.clone()));
                    if implementation.trait_.is_some() {
                        continue;
                    }
                    (&it.name, self.function(it, place))
                }
                _ => continue,
            };
            self.members
                .entry((at, name.text.clone()))
                .or_insert(declared);
        }
        self.targets.insert(at, target);
    }

    fn mention(&mut self, span: Span, declared: usize) {
        self.mentions.push(Mention {
            span,
            declared,
            place: self.place,
            in_signature: self.in_signature,
        });
    }

    /// `name` of the `impl` the walk is in. Whether it has one.
    pub(super) fn member(&mut self, name: &Ident) -> bool {
        let declared = self
            .members
            .get(&(self.place.0, name.text.clone()))
            .copied();
        if let Some(declared) = declared {
            self.mention(name.span, declared);
        }
        declared.is_some()
    }

    pub(super) fn attribute(&mut self, name: &Ident) {
        if let Some(&declared) = self.attributes.get(&name.text) {
            self.mention(name.span, declared);
        }
    }

    /// A path that no local answers to.
    pub(super) fn path(&mut self, path: &Path, role: Role) {
        let mut segments = &path.segments[..];
        if segments.is_empty() || path.is_boolean_literal() {
            return;
        }
        let target = self.targets.get(&self.place.0).cloned();
        let own = self.module.len();
        if segments.len() > 1 && segments[0].text == "self" {
            // `self::x` reads an attribute of the receiver, where there is one.
            if target.is_some() && role == Role::Value {
                return self.attribute(&segments[1]);
            }
            segments = &segments[1..];
        } else if segments.len() > own
            && segments.iter().zip(&self.module).all(|(a, b)| a.text == *b)
        {
            segments = &segments[own..];
        }
        let first = &segments[0];
        if let (Some(target), Some(second)) = (&target, segments.get(1)) {
            if first.text == "Self" {
                self.member(second);
                return;
            }
            if first.text == *target {
                self.member(second);
            }
        }
        if let (Some(target), 1) = (target, segments.len()) {
            let key = (target, first.text.clone());
            if role == Role::Value && self.fields.contains(&key)
                || role != Role::Type && self.member(first)
                || role == Role::Call && self.methods.contains(&key)
            {
                return;
            }
        }
        if let Some(&declared) = self.items.get(&first.text) {
            // A port or a field may have a function's name.
            let is_function = self.declared[declared].kind == Kind::Function;
            if role != Role::Value || !is_function || segments.len() > 1 {
                self.mention(first.span, declared);
            }
        }
        if let (Role::Value, [_, name]) = (role, segments) {
            self.attribute(name);
        }
    }

    /// Report each declaration that is used above it, at its first use.
    /// `text` is the module's.
    pub(super) fn report(&self, text: &str, sink: &mut DiagnosticSink) {
        let mut reported = HashSet::new();
        for mention in self.above() {
            let declared = &self.declared[mention.declared];
            if !reported.insert(mention.declared) {
                continue;
            }
            let what = match declared.kind {
                Kind::Constant => "value",
                Kind::Function => "function",
                Kind::Type => "type",
                Kind::Trait => "trait",
                Kind::Attribute => "attribute",
                Kind::Import => "name",
            };
            let error = unknown(what, &declared.name, mention.span, declared.span);
            let user = self.user(mention.place, declared);
            let is_cycle = self.needs(declared.place, user);
            let (help, edits) = if is_cycle && declared.signature.is_some() {
                let help = format!(
                    "they call each other: declare it above with `fn {}(..);`, without a body",
                    declared.name
                );
                (help, self.forward(text, user, declared))
            } else if is_cycle {
                // No order is right.
                let help = "each is defined in terms of the other: take one of the uses out";
                (help.to_string(), None)
            } else {
                let help = DECLARE_ABOVE.to_string();
                let mut moved = Vec::new();
                self.with_needed(declared.place, user, &mut HashSet::new(), &mut moved);
                let moved: Vec<Span> = moved.iter().map(|it| self.extents[it]).collect();
                (help, move_above(text, &moved, self.extents[&user]))
            };
            sink.emit(
                error
                    .help(help)
                    .suggest_edits(edits.unwrap_or_default(), Applicability::MachineApplicable),
            );
        }
    }

    /// The uses that stand above the declaration.
    fn above(&self) -> impl Iterator<Item = &Mention> {
        self.mentions.iter().filter(|mention| {
            let declared = self.declared[mention.declared].place;
            declared > mention.place && declared != (mention.place.0, None)
        })
    }

    /// Settle the first use above its declaration in `module`, which this is
    /// of. Whether there was one.
    pub(super) fn settle(&self, module: &mut Module) -> bool {
        let Some(mention) = self.above().next() else {
            return false;
        };
        let declared = &self.declared[mention.declared];
        let user = self.user(mention.place, declared);
        let is_cycle = self.needs(declared.place, user);
        match (user.1, declared.place) {
            (Some(user), (at, Some(from))) => {
                let Item::Impl(implementation) = &mut module.items[at] else {
                    return false;
                };
                let member = match &implementation.items[from] {
                    ImplItem::Fn(it) if is_cycle => ImplItem::Fn(without_body(it)),
                    _ => implementation.items.remove(from),
                };
                implementation.items.insert(user, member);
            }
            (_, (from, _)) => {
                let item = match &module.items[from] {
                    Item::Fn(it) if is_cycle => Item::Fn(without_body(it)),
                    _ => module.items.remove(from),
                };
                module.items.insert(user.0, item);
            }
        }
        true
    }

    /// The place `declared` has to be above of for the use at `place`.
    fn user(&self, place: Place, declared: &Declared) -> Place {
        match declared.place.1 {
            Some(_) => place,
            None => (place.0, None),
        }
    }

    fn mentions_of(&self, place: Place) -> impl Iterator<Item = &Mention> {
        (self.mentions.iter()).filter(move |it| within(it.place, place))
    }

    /// Whether what stands at `place` names `user`, itself or through others.
    fn needs(&self, place: Place, user: Place) -> bool {
        let mut seen = HashSet::from([place]);
        let mut open = vec![place];
        while let Some(place) = open.pop() {
            for mention in self.mentions_of(place) {
                let needed = self.declared[mention.declared].place;
                if needed == user {
                    return true;
                }
                if seen.insert(needed) {
                    open.push(needed);
                }
            }
        }
        false
    }

    /// What has to move with `place` to stand above `user`: what it needs
    /// that is further down comes first.
    fn with_needed(
        &self,
        place: Place,
        user: Place,
        seen: &mut HashSet<Place>,
        moved: &mut Vec<Place>,
    ) {
        if !seen.insert(place) {
            return;
        }
        for mention in self.mentions_of(place) {
            let needed = self.declared[mention.declared].place;
            if needed > user && !within(needed, place) {
                self.with_needed(needed, user, seen, moved);
            }
        }
        moved.push(place);
    }

    /// The edit that declares a function's signature above `user`.
    fn forward(&self, text: &str, user: Place, declared: &Declared) -> Option<Vec<SuggestionEdit>> {
        let is_known = (self.mentions_of(declared.place))
            .filter(|it| it.in_signature)
            .all(|it| self.declared[it.declared].place < user);
        let (whole, user) = (declared.whole, self.extents[&user]);
        if !is_known || whole.expansion != 0 || user.expansion != 0 {
            return None;
        }
        let start = with_modifiers(text, whole.start as usize);
        let signature = text.get(start..declared.signature? as usize)?.trim_end();
        if signature.contains("//") {
            return None;
        }
        let at = chunk(text, user)?.0;
        let gap = gap(text, at);
        Some(vec![edit(user, at, at, format!("{signature};{gap}"))])
    }
}

fn without_body(function: &FnDecl) -> FnDecl {
    FnDecl {
        body: None,
        ..function.clone()
    }
}

fn texts_of(path: &str) -> Vec<String> {
    path.split("::").map(str::to_string).collect()
}

/// Whether `place` is `outer` or a member of it.
fn within(place: Place, outer: Place) -> bool {
    place == outer || outer == (place.0, None)
}

/// The names that `use path::*;` offers.
fn exports(modules: &[Module], path: &[String], depth: usize, names: &mut HashSet<String>) {
    let here = path.join("::");
    let Some((last, parent)) = path.split_last().filter(|_| depth < 16) else {
        return;
    };
    for module in modules {
        let at = texts(&module.path.segments);
        for item in &module.items {
            let (is_pub, name) = match item {
                Item::Enum(it) if at == parent && it.name.text == *last => {
                    names.extend(it.variants.iter().map(|it| it.name.text.clone()));
                    continue;
                }
                _ if at != path => continue,
                Item::Const(it) => (it.is_pub, &it.name),
                Item::Fn(it) => (it.is_pub, &it.name),
                Item::Struct(it) => (it.is_pub, &it.name),
                Item::View(it) => (it.is_pub, &it.name),
                Item::Enum(it) => (it.is_pub, &it.name),
                Item::Entity(it) => (it.is_pub, &it.name),
                Item::Trait(it) => (it.is_pub, &it.name),
                Item::Using(it) => match &it.kind {
                    UsingKind::Alias { name, .. } => (it.is_pub, name),
                    UsingKind::Import {
                        base,
                        names: leaves,
                    } if it.is_pub => {
                        for leaf in leaves {
                            if !leaf.glob {
                                names.insert(leaf.binding().text.clone());
                                continue;
                            }
                            let mut from = texts(&base.segments);
                            from.extend(texts(&leaf.via));
                            let from = crate::syntax::item_names::absolute(&from, &here);
                            exports(modules, &from, depth + 1, names);
                        }
                        continue;
                    }
                    UsingKind::Import { .. } => continue,
                },
                _ => continue,
            };
            if is_pub {
                names.insert(name.text.clone());
            }
        }
    }
}

// --- forward declarations ----------------------------------------------------

/// Take the forward declarations out of `module`, each of which has its body
/// further down in the same module or `impl`, with the same signature.
pub(super) fn take_forward(module: &mut Module, sink: &mut DiagnosticSink) {
    let functions = module.items.iter().map(|item| match item {
        Item::Fn(function) => Some(function),
        _ => None,
    });
    let taken = forwards(functions.collect(), sink);
    remove(&mut module.items, &taken);
    for item in &mut module.items {
        if let Item::Impl(implementation) = item {
            let functions = implementation.items.iter().map(|item| match item {
                ImplItem::Fn(function) => Some(function),
                _ => None,
            });
            let taken = forwards(functions.collect(), sink);
            remove(&mut implementation.items, &taken);
        }
    }
}

fn remove<T>(items: &mut Vec<T>, taken: &HashSet<usize>) {
    let mut at = 0..;
    items.retain(|_| at.next().is_none_or(|at| !taken.contains(&at)));
}

/// The places of the forward declarations among `functions`. One without a
/// body stays, which the checker reports.
fn forwards(functions: Vec<Option<&FnDecl>>, sink: &mut DiagnosticSink) -> HashSet<usize> {
    let mut taken = HashSet::new();
    let mut first: HashMap<&str, &FnDecl> = HashMap::new();
    let bodies: HashMap<&str, &FnDecl> = (functions.iter().flatten())
        .filter(|it| it.body.is_some())
        .map(|it| (it.name.text.as_str(), *it))
        .collect();
    for (at, function) in functions.iter().enumerate() {
        let Some(function) = function else { continue };
        let name = function.name.text.as_str();
        let before = first.get(name).copied();
        first.entry(name).or_insert(function);
        if function.body.is_some() {
            continue;
        }
        if let Some(before) = before {
            taken.insert(at);
            let error = Diagnostic::error(format!("`{name}` is declared above already"))
                .with_code(codes::DUPLICATE_ITEM)
                .at(function.name.span)
                .label(before.name.span, "first declared here")
                .help("remove this one: a function is declared once, above its body");
            sink.emit(error);
        } else if let Some(body) = bodies.get(name) {
            taken.insert(at);
            if let Some(what) = difference(function, body) {
                let error = Diagnostic::error(format!(
                    "the body of `{name}` has {what} than its declaration"
                ))
                .with_code(codes::TYPE_MISMATCH)
                .at(body.name.span)
                .label(function.name.span, "declared here")
                .help("write the same signature in both");
                sink.emit(error);
            }
        }
    }
    taken
}

/// What tells the signatures of a forward declaration and its body apart.
fn difference(forward: &FnDecl, body: &FnDecl) -> Option<&'static str> {
    let params = |function: &FnDecl| -> Vec<_> {
        let of = |it: &FnParam| (it.is_self, it.ty.as_ref().map(pretty::type_str));
        function.params.iter().map(of).collect()
    };
    let names = |function: &FnDecl| -> Vec<_> {
        let of = |it: &FnParam| it.name.as_ref().map(|name| name.text.clone());
        function.params.iter().map(of).collect()
    };
    let result = |function: &FnDecl| function.ret.as_ref().map(pretty::type_str);
    let has_directive = forward.inline != Inline::Auto || forward.track_caller;
    if forward.is_pub != body.is_pub {
        Some("another visibility")
    } else if forward.is_static != body.is_static {
        Some("another receiver")
    } else if pretty::params(&forward.generics) != pretty::params(&body.generics) {
        Some("other type parameters")
    } else if params(forward) != params(body) {
        Some("other parameters")
    } else if names(forward) != names(body) {
        Some("other parameter names")
    } else if result(forward) != result(body) {
        Some("another result")
    } else if has_directive
        && (forward.inline, forward.track_caller) != (body.inline, body.track_caller)
    {
        Some("other directives")
    } else {
        None
    }
}

// --- edits -------------------------------------------------------------------

fn edit(of: Span, start: usize, end: usize, replacement: String) -> SuggestionEdit {
    SuggestionEdit {
        span: Span::new(of.file, start as u32..end as u32),
        replacement,
    }
}

/// `start` of a declaration, before `pub`, `static` and the like.
fn with_modifiers(text: &str, mut start: usize) -> usize {
    while let Some(before) = text.get(..start).map(str::trim_end) {
        let word = before.rsplit(|c: char| !c.is_alphanumeric()).next();
        match word {
            Some(word @ ("pub" | "static" | "extern")) => start = before.len() - word.len(),
            _ => break,
        }
    }
    start
}

/// The text of a declaration with its directives and the comments on it: on
/// the lines directly above and behind it.
fn chunk(text: &str, whole: Span) -> Option<(usize, usize)> {
    let mut start = with_modifiers(text, whole.start as usize);
    loop {
        let before = text.get(..start)?;
        let trimmed = before.trim_end();
        let lines = before[trimmed.len()..].matches('\n').count();
        if trimmed.ends_with(']') && lines < 2 {
            let mut depth = 0;
            let open = trimmed.char_indices().rev().find(|(_, c)| {
                depth += i32::from(*c == ']') - i32::from(*c == '[');
                depth == 0
            });
            match open {
                Some((open, _)) if trimmed[..open].ends_with('#') => {
                    start = open - 1;
                    continue;
                }
                _ => {}
            }
        }
        let line = trimmed.rfind('\n').map_or(0, |at| at + 1);
        if lines == 1 && trimmed[line..].trim_start().starts_with("//") {
            start = line + trimmed[line..].find("//")?;
            continue;
        }
        break;
    }
    let end = whole.end as usize;
    let rest = text.get(end..)?.lines().next().unwrap_or_default();
    let end = match rest.trim_start().starts_with("//") {
        true => end + rest.len(),
        false => end,
    };
    Some((start, end))
}

/// What separates a declaration put at `at` from the one there.
fn gap(text: &str, at: usize) -> String {
    let line = text[..at].rsplit('\n').next().unwrap_or_default();
    match line.trim().is_empty() {
        true => format!("\n{line}"),
        false => " ".to_string(),
    }
}

/// The edits that move the declarations at `moved` above the one at `user`.
/// `None` where a macro made one.
pub(super) fn move_above(text: &str, moved: &[Span], user: Span) -> Option<Vec<SuggestionEdit>> {
    let is_written = |it: &Span| it.expansion == 0 && it.file == user.file;
    if user.expansion != 0 || !moved.iter().all(is_written) {
        return None;
    }
    let (at, _) = chunk(text, user)?;
    let gap = gap(text, at);
    let mut above = String::new();
    let mut edits = Vec::new();
    for it in moved {
        let (start, end) = chunk(text, *it)?;
        let source = &text[start..end];
        let last = source.lines().last().unwrap_or_default();
        if at >= start || gap == " " && last.contains("//") {
            return None;
        }
        // A blank line above it goes with it.
        let line = text[..start].rfind('\n').map_or(0, |at| at + 1);
        let is_alone = text[line..start].trim().is_empty()
            && text[end..].chars().next().is_none_or(|next| next == '\n');
        let is_apart = is_alone && text[..line].ends_with("\n\n");
        let (from, to) = match is_alone {
            true => (line.saturating_sub(1 + usize::from(is_apart)), end),
            false => (start, end + usize::from(text[end..].starts_with(' '))),
        };
        above.push_str(source);
        if is_apart && gap.starts_with('\n') {
            above.push('\n');
        }
        above.push_str(&gap);
        edits.push(edit(user, from, to, String::new()));
    }
    edits.insert(0, edit(user, at, at, above));
    Some(edits)
}
