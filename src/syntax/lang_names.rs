//! The library's lang items by name, for the syntax passes that run before
//! name resolution (`sum`, `try_op`, `methods`, `macros`). Which declaration
//! has a role is written in `core` and `std` (`attr lang for Option =
//! "option";`); [`LangNames`] answers what a path of a module means by it, so
//! that a renamed library type keeps its role and a program's own type of the
//! name does not get one.

use crate::syntax::ast::*;
use crate::syntax::item_names::{module_name, ItemNames};
use std::collections::HashMap;

/// The types and traits a program's modules name, and the roles the library's
/// have.
pub struct LangNames {
    names: ItemNames,
    /// A role's module and declaration.
    roles: HashMap<String, (String, String)>,
}

impl LangNames {
    /// The names and roles declared in `modules`.
    pub fn new(modules: &[Module]) -> Self {
        let names = ItemNames::new(modules, |item| match item {
            Item::Struct(declaration) => Some(&declaration.name),
            Item::Enum(declaration) => Some(&declaration.name),
            Item::Trait(declaration) => Some(&declaration.name),
            Item::Using(Using {
                kind: UsingKind::Alias { name, .. },
                ..
            }) => Some(name),
            _ => None,
        });
        let mut roles = HashMap::new();
        for module in modules {
            let at = module_name(module);
            if !crate::resolve::is_library_module(&at) {
                continue;
            }
            for item in &module.items {
                let Item::AttrBinding(AttrBinding {
                    name,
                    object: Some(object),
                    value: Expr::StrLit { text, .. },
                    ..
                }) = item
                else {
                    continue;
                };
                if matches!(name.segments.as_slice(), [name] if name.text == "lang") {
                    roles.insert(
                        text.trim_matches('"').to_string(),
                        (at.clone(), object.text.clone()),
                    );
                }
            }
        }
        LangNames { names, roles }
    }

    /// Whether a path written in module `from` names the item of `role`.
    pub fn is(&self, from: &str, path: &Path, role: &str) -> bool {
        self.roles.get(role).is_some_and(|item| {
            self.names.resolve_path(from, &path.segments).as_ref() == Some(item)
        })
    }

    /// How module `from` writes the item of `role`: its name, where that means
    /// it there, else its full path.
    pub fn path(&self, from: &str, role: &str) -> Option<Vec<String>> {
        let item = self.roles.get(role)?;
        let (module, name) = item;
        if self.names.resolve(from, name).as_ref() == Some(item) {
            return Some(vec![name.clone()]);
        }
        let mut path: Vec<String> = module.split("::").map(str::to_string).collect();
        path.push(name.clone());
        Some(path)
    }

    /// The type or trait a path written in module `from` names, by its module
    /// and name.
    pub fn declaration(&self, from: &str, path: &Path) -> Option<(String, String)> {
        self.names.resolve_path(from, &path.segments)
    }
}
