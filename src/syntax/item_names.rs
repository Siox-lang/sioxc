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

/// The items of one kind (structs, enums, …) by module, and each module's
/// named imports.
pub struct ItemNames {
    declared: HashSet<(String, String)>,
    uses: HashMap<String, HashMap<String, (String, String)>>,
    globs: HashMap<String, Vec<String>>,
}

impl ItemNames {
    /// The items `name_of` names in each module.
    pub fn new(modules: &[Module], name_of: impl Fn(&Item) -> Option<&Ident>) -> Self {
        let mut declared = HashSet::new();
        let mut uses = HashMap::new();
        let mut globs: HashMap<String, Vec<String>> = HashMap::new();
        for module in modules {
            let at = module_name(module);
            for item in &module.items {
                if let Some(name) = name_of(item) {
                    declared.insert((at.clone(), name.text.clone()));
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
                    let from = base
                        .segments
                        .iter()
                        .chain(&name.via)
                        .map(|segment| segment.text.as_str())
                        .collect::<Vec<_>>()
                        .join("::");
                    if name.glob {
                        globs.entry(at.clone()).or_default().push(from);
                        continue;
                    }
                    let local = name.local.as_ref().unwrap_or(&name.name).text.clone();
                    imports.insert(local, (from, name.name.text.clone()));
                }
            }
        }
        ItemNames {
            declared,
            uses,
            globs,
        }
    }

    /// The item `name` means in module `from`: its own, else one it imports by
    /// name, else through a glob, else the only one of the name, else the
    /// prelude's (core or std).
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
            .or_else(|| only(self.declared.iter().filter(|(_, item)| item == name)))
            // Else the prelude's: a name no module of its own declares, as
            // `Iterator` in std beside a test's own `trait Iterator`.
            .or_else(|| {
                only(self.declared.iter().filter(|(module, item)| {
                    item == name
                        && ["core", "std"]
                            .iter()
                            .any(|root| module == root || module.starts_with(&format!("{root}::")))
                }))
            })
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

    /// The item a path means in module `from`: `m1::Pt` by its prefix, `Pt`
    /// as [`Self::resolve`] finds it.
    pub fn resolve_path(&self, from: &str, segments: &[Ident]) -> Option<(String, String)> {
        let (last, prefix) = segments.split_last()?;
        if !prefix.is_empty() {
            let module = prefix
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join("::");
            let key = (module, last.text.clone());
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

/// The one item an iterator yields, if exactly one.
fn only<'a>(mut items: impl Iterator<Item = &'a (String, String)>) -> Option<(String, String)> {
    match (items.next(), items.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    }
}
