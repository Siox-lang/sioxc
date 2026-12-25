//! Which module's item a bare name means, for the syntax passes that run
//! before name resolution (`sum`, `methods`). Keyed by bare name across every
//! loaded module, another module's item of the same name stood in for a
//! module's own (#912, #916). A name is the module's own item, else the one
//! it imports by `use`, else the only item of that name in any module.

use crate::syntax::ast::*;
use std::collections::{HashMap, HashSet};

/// A module's path as written: `app`, `std::linalg`.
pub fn module_name(module: &Module) -> String {
    module
        .path
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join("::")
}

/// A path with a leading `self::`/`super::` made absolute from module `here`.
pub(crate) fn absolute(path: &[String], here: &str) -> Vec<String> {
    let mut module: Vec<String> = here.split("::").map(str::to_string).collect();
    match path.first().map(String::as_str) {
        Some("self") => module
            .into_iter()
            .chain(path[1..].iter().cloned())
            .collect(),
        Some("super") => {
            let mut rest = path;
            while rest.first().map(String::as_str) == Some("super") {
                module.pop();
                rest = &rest[1..];
            }
            module.into_iter().chain(rest.iter().cloned()).collect()
        }
        _ => path.to_vec(),
    }
}

/// The items of one kind (structs, enums, …) by module, and each module's
/// named imports.
pub struct ItemNames {
    declared: HashSet<(String, String)>,
    /// The modules declaring each name.
    declaring: HashMap<String, Vec<String>>,
    modules: HashSet<String>,
    uses: HashMap<String, HashMap<String, (String, String)>>,
    globs: HashMap<String, Vec<String>>,
    /// What each module's block-level `use`s bind, `None` where two differ.
    /// ponytail: read anywhere in the module and beneath its own names; a
    /// scoped table if a block import ever shadows one of those here.
    blocks: HashMap<String, HashMap<String, Option<(String, String)>>>,
}

impl ItemNames {
    /// The items `name_of` names in each module.
    pub fn new(modules: &[Module], name_of: impl Fn(&Item) -> Option<&Ident>) -> Self {
        let mut declared = HashSet::new();
        let mut declaring: HashMap<String, Vec<String>> = HashMap::new();
        let mut uses = HashMap::new();
        let mut globs: HashMap<String, Vec<String>> = HashMap::new();
        let mut blocks = HashMap::new();
        for module in modules {
            let at = module_name(module);
            for item in &module.items {
                if let Some(name) = name_of(item) {
                    if declared.insert((at.clone(), name.text.clone())) {
                        let modules = declaring.entry(name.text.clone()).or_default();
                        modules.push(at.clone());
                    }
                }
            }
            let imports: &mut HashMap<String, (String, String)> =
                uses.entry(at.clone()).or_default();
            for item in &module.items {
                let Item::Using(Using {
                    kind: UsingKind::Import { base, names },
                    ..
                }) = item
                else {
                    continue;
                };
                for name in names {
                    let (from, item, local) = import(base, name, &at);
                    if name.glob {
                        globs.entry(at.clone()).or_default().push(from);
                    } else {
                        imports.insert(local, (from, item));
                    }
                }
            }
            for using in &module.block_uses {
                let UsingKind::Import { base, names } = &using.kind else {
                    continue;
                };
                let bound: &mut HashMap<String, Option<(String, String)>> =
                    blocks.entry(at.clone()).or_default();
                for name in names.iter().filter(|name| !name.glob) {
                    let (from, item, local) = import(base, name, &at);
                    let target = Some((from, item));
                    bound
                        .entry(local)
                        .and_modify(|seen| {
                            if *seen != target {
                                *seen = None;
                            }
                        })
                        .or_insert(target);
                }
            }
        }
        ItemNames {
            declared,
            declaring,
            modules: modules.iter().map(module_name).collect(),
            uses,
            globs,
            blocks,
        }
    }

    /// The item `name` means in module `from`: its own, else one it imports by
    /// name, else through a glob, else one a block of it imports, else the
    /// only one of the name, else the prelude's (core or std).
    pub fn resolve(&self, from: &str, name: &str) -> Option<(String, String)> {
        let key = (from.to_string(), name.to_string());
        if self.declared.contains(&key) {
            return Some(key);
        }
        if let Some(declared) = self.imported(&key, 16) {
            return Some(declared);
        }
        let globbed = self.globs.get(from).into_iter().flatten();
        only(globbed.filter_map(|module| self.declared.get(&(module.clone(), name.to_string()))))
            .cloned()
            .or_else(|| {
                let bound = self.block_import(from, name)?;
                let declared = self.declared.get(bound).cloned();
                declared.or_else(|| self.imported(bound, 16))
            })
            .or_else(|| {
                let modules = self.declaring.get(name)?;
                // Else the prelude's: a name no module of its own declares,
                // as `Iterator` in std beside a test's own `trait Iterator`.
                let library = |module: &&String| {
                    ["core", "std"].contains(&module.split("::").next().unwrap_or_default())
                };
                let module =
                    only(modules.iter()).or_else(|| only(modules.iter().filter(library)))?;
                Some((module.clone(), name.to_string()))
            })
    }

    /// What a block-level `use` of module `from` binds `name` to.
    fn block_import(&self, from: &str, name: &str) -> Option<&(String, String)> {
        self.blocks.get(from)?.get(name)?.as_ref()
    }

    /// Whether `name` alone means an item in module `from`: its own, or one it
    /// imports.
    pub fn visible(&self, from: &str, name: &str) -> bool {
        let key = (from.to_string(), name.to_string());
        self.declared.contains(&key) || self.imported(&key, 16).is_some()
    }

    /// The declaration a name of a module reaches through its imports: `pub
    /// use m_orig::Msg;` makes `m_reexport::Msg` that `Msg` (#951). `depth`
    /// ends a cycle of re-exports.
    fn imported(&self, key: &(String, String), depth: u32) -> Option<(String, String)> {
        let follow = |next: (String, String)| {
            if self.declared.contains(&next) {
                return Some(next);
            }
            self.imported(&next, depth.checked_sub(1)?)
        };
        let named = self.uses.get(&key.0).and_then(|uses| uses.get(&key.1));
        if let Some(found) = named.and_then(|next| follow(next.clone())) {
            return Some(found);
        }
        // Through a re-exporting glob, when they agree on one declaration.
        let mut globbed = (self.globs.get(&key.0).into_iter().flatten())
            .filter_map(|module| follow((module.clone(), key.1.clone())));
        let first = globbed.next()?;
        globbed.all(|other| other == first).then_some(first)
    }

    /// The loaded module a leading `name` means in module `from`: the one it
    /// imports (`use a::m;`, through re-exports and globs), else the root
    /// module of that name.
    pub fn module(&self, from: &str, name: &str) -> Option<String> {
        self.imported_module(from, name, 16)
            .or_else(|| self.modules.get(name).cloned())
    }

    fn imported_module(&self, from: &str, name: &str, depth: u32) -> Option<String> {
        let named = self.uses.get(from).and_then(|uses| uses.get(name));
        if let Some((base, item)) = named {
            return self.member_module(base, item, depth);
        }
        let mut globs = self.globs.get(from).into_iter().flatten();
        globs.find_map(|base| self.member_module(base, name, depth))
    }

    /// The module `base::name` is, declared there or re-exported.
    pub fn member_module(&self, base: &str, name: &str, depth: u32) -> Option<String> {
        let full = if base.is_empty() {
            name.to_string()
        } else {
            format!("{base}::{name}")
        };
        if self.modules.contains(&full) {
            return Some(full);
        }
        self.imported_module(base, name, depth.checked_sub(1)?)
    }

    /// The item a path means in module `from`: `m1::Pt` by its prefix, `Pt`
    /// as [`Self::resolve`] finds it.
    pub fn resolve_path(&self, from: &str, segments: &[Ident]) -> Option<(String, String)> {
        let (last, prefix) = segments.split_last()?;
        if !prefix.is_empty() {
            let prefix: Vec<String> = prefix.iter().map(|s| s.text.clone()).collect();
            let mut module = absolute(&prefix, from);
            if module == prefix {
                let imported = self.imported_module(from, &prefix[0], 16).or_else(|| {
                    let (base, item) = self.block_import(from, &prefix[0])?;
                    self.member_module(base, item, 16)
                });
                if let Some(imported) = imported {
                    module[0] = imported;
                }
            }
            let key = (module.join("::"), last.text.clone());
            if self.declared.contains(&key) {
                return Some(key);
            }
            if let Some(declared) = self.imported(&key, 16) {
                return Some(declared);
            }
        }
        self.resolve(from, &last.text)
    }
}

/// One import of module `at`: the module it reads, the name there and the
/// name it binds. `use a::b::{self};` reads `b` in `a`.
pub fn import(base: &Path, name: &ImportName, at: &str) -> (String, String, String) {
    let path: Vec<String> = (base.segments.iter().chain(&name.via))
        .map(|segment| segment.text.clone())
        .collect();
    let mut from = absolute(&path, at);
    let item = match name.name.text.as_str() {
        "self" => from.pop().unwrap_or_default(),
        item => item.to_string(),
    };
    let local = (name.local.as_ref()).map_or_else(|| item.clone(), |local| local.text.clone());
    (from.join("::"), item, local)
}

/// The name of a type an item declares: a struct, an enum, an entity or an
/// alias.
pub fn type_name(item: &Item) -> Option<&Ident> {
    match item {
        Item::Struct(declaration) => Some(&declaration.name),
        Item::Enum(declaration) => Some(&declaration.name),
        Item::Entity(declaration) => Some(&declaration.name),
        Item::Using(Using {
            kind: UsingKind::Alias { name, .. },
            ..
        }) => Some(name),
        _ => None,
    }
}

/// The one item an iterator yields, if exactly one.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}
