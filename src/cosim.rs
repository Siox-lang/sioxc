//! A Siox block inside another simulator (`docs/proposals/vpi-vhpi.md`).
//!
//! The block is compiled as the only instance of a small generated test whose
//! signals are its ports. The host writes and reads those signals, so nothing
//! else in the compiler knows of a host. In the host's language the block is a
//! shell with the same ports, which this module writes.

use crate::ir::{LayoutKind, ScalarDomain};
use crate::ir::{OutsideBlock, OutsideKind, OutsidePort};
use crate::syntax::ast::{Direction, EntityDecl, Item};

/// The generated test, and the instance of the block in it.
pub(crate) const HOST: &str = "SioxOutsideHost";
const INSTANCE: &str = "siox_block";

/// A block to be hosted: what is compiled, and the ports to connect.
pub(crate) struct Hosted {
    /// The source with the generated test after it.
    pub source: String,
    /// The entity's name.
    pub name: String,
    /// Its ports, and which are inputs.
    pub ports: Vec<(String, bool)>,
}

impl Hosted {
    /// Put the entity `top` of `source`, or its only one, in a generated test.
    pub fn new(source: &str, top: Option<&str>) -> Result<Self, String> {
        let mut sources = crate::diag::SourceMap::new();
        let file = sources.add("outside".to_owned(), source.to_owned());
        // The operators of imported modules are not known here, so an expression
        // may not parse; the compiler reports what is really wrong. An entity
        // and its ports have none.
        let mut errors = crate::diag::DiagnosticSink::default();
        let module = crate::syntax::parse_module(file, source, &mut errors);
        let entities = module.items.iter().filter_map(|item| match item {
            Item::Entity(entity) => Some(entity),
            _ => None,
        });
        let is_test = |entity: &EntityDecl| entity.ports.is_empty();
        let found: Vec<_> = entities
            .filter(|entity| match top {
                Some(top) => entity.name.text == top,
                None => !is_test(entity),
            })
            .collect();
        let entity = match (found.as_slice(), top) {
            ([entity], _) => *entity,
            ([], Some(top)) => return Err(format!("no entity named `{top}`")),
            ([], None) => return Err("no entity with ports".to_owned()),
            _ => return Err("several entities; choose one with --top".to_owned()),
        };
        let name = &entity.name.text;
        if !entity.params.params.is_empty() {
            return Err(format!(
                "`{name}` is generic; give another simulator an entity that instantiates it"
            ));
        }
        let mut ports = Vec::new();
        let (mut signals, mut connected) = (String::new(), String::new());
        for port in &entity.ports {
            let input = match port.dir {
                Some(Direction::In) => true,
                Some(Direction::Out) => false,
                Some(Direction::Inout) | None => {
                    return Err(format!(
                        "port `{}` of `{name}` goes both ways, which another simulator \
                         cannot be given yet",
                        port.name.text
                    ))
                }
            };
            let of = crate::syntax::pretty::type_str(&port.ty);
            let port = &port.name.text;
            signals.push_str(&format!("    let {port}: {of};\n"));
            connected.push_str(&format!(" .{port} = {port},"));
            ports.push((port.clone(), input));
        }
        let connected = connected.trim_end_matches(',');
        let source = format!(
            "{source}\n#[test] entity {HOST} {{}}\nimpl {HOST} {{\n{signals}    \
             let {INSTANCE}: {name} = {{{connected} }};\n}}\n"
        );
        Ok(Self {
            source,
            name: name.clone(),
            ports,
        })
    }

    /// The hosted block in the design of the generated test.
    pub fn block(&self, design: &crate::ir::Design) -> Result<OutsideBlock, String> {
        let mut ports = design.outside_ports(&format!("{HOST}.{INSTANCE}"), &self.ports)?;
        // VHDL and its `foo_bar` for `foo.bar` can make one name of two.
        let mut taken = std::collections::HashSet::new();
        for port in &mut ports {
            if !taken.insert(port.name.to_ascii_lowercase()) {
                return Err(format!(
                    "two ports are both `{}` for another simulator",
                    port.name
                ));
            }
            port.name = vhdl_name(&port.name);
        }
        Ok(OutsideBlock {
            name: self.name.clone(),
            ports,
        })
    }
}

/// The words VHDL-2019 does not allow as a name.
const VHDL_WORDS: &str = "abs access after alias all and architecture array assert assume \
    assume_guarantee attribute begin block body buffer bus case component configuration constant \
    context cover default disconnect downto else elsif end entity exit fairness file for force \
    function generate generic group guarded if impure in inertial inout is label library linkage \
    literal loop map mod nand new next nor not null of on open or others out package parameter \
    port postponed private procedure process property protected pure range record register reject \
    release rem report restrict restrict_guarantee return rol ror select sequence severity shared \
    signal sla sll sra srl strong subtype then to transport type unaffected units until use \
    variable view vmode vpkg vprop vunit wait when while with xnor xor";

/// `name` as a VHDL identifier, an extended one where a basic one cannot be it.
fn vhdl_name(name: &str) -> String {
    let basic = name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.ends_with('_')
        && !name.contains("__")
        && !(VHDL_WORDS.split_whitespace()).any(|word| word.eq_ignore_ascii_case(name));
    if basic {
        name.to_owned()
    } else {
        format!("\\{name}\\")
    }
}

fn vhdl_type(port: &OutsidePort) -> String {
    match port.kind {
        OutsideKind::Real => return "real".to_owned(),
        OutsideKind::Integer => {
            let within = |bound: i64| i32::try_from(bound).is_ok();
            return match &port.layout.kind {
                LayoutKind::Scalar {
                    value_range: Some((low, high)),
                    ..
                } if within(*low) && within(*high) => {
                    format!("integer range {} to {}", low.min(high), low.max(high))
                }
                LayoutKind::Scalar {
                    domain: ScalarDomain::Natural,
                    ..
                } => "natural".to_owned(),
                _ => "integer".to_owned(),
            };
        }
        OutsideKind::Symbols => {}
    }
    let logic = port.symbols.len() > 2;
    let Some((left, right)) = port.bounds else {
        return match (logic, port.symbols.as_str()) {
            (true, _) => "std_logic",
            (false, "FT") => "boolean",
            (false, _) => "bit",
        }
        .to_owned();
    };
    let number = match &port.layout.kind {
        LayoutKind::Packed { family, signed, .. } if !family.is_empty() => Some(*signed),
        _ => None,
    };
    let of = match (logic, number) {
        (true, Some(true)) => "ieee.numeric_std.signed",
        (true, Some(false)) => "ieee.numeric_std.unsigned",
        (true, None) => "std_logic_vector",
        (false, _) => "bit_vector",
    };
    // A VHDL vector has no labels below zero.
    let (left, right) = if left.min(right) < 0 {
        (i64::from(port.elements) - 1, 0)
    } else {
        (left, right)
    };
    let direction = if left < right { "to" } else { "downto" };
    format!("{of}({left} {direction} {right})")
}

/// The VHDL entity that stands for `block`, which the plugin fills.
pub fn vhdl_shell(block: &OutsideBlock) -> String {
    let name = vhdl_name(&block.name);
    let ports: Vec<_> = (block.ports.iter())
        .map(|port| {
            let direction = if port.input { "in" } else { "out" };
            format!("    {} : {direction} {}", port.name, vhdl_type(port))
        })
        .collect();
    format!(
        "-- Written by sioxc. The Siox block `{}` for a VHDL simulation: load its\n\
         -- library as a VHPI plugin, which reads and drives these ports.\n\
         library ieee;\nuse ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n\n\
         entity {name} is\n  port (\n{}\n  );\nend entity;\n\n\
         architecture siox of {name} is\n  \
         -- The plugin changes it for one more delta cycle.\n  \
         signal siox_again : bit;\nbegin\nend architecture;\n",
        block.name,
        ports.join(";\n")
    )
}
