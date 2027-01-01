//! A Siox block inside another simulator (siox-paper, `docs/co-simulation.md`).
//!
//! The block is compiled as the only instance of a small generated test whose
//! signals are its ports. The host writes and reads those signals, so nothing
//! else in the compiler knows of a host. In the host's language the block is a
//! shell with the same ports, which this module writes.

use crate::ir::{LayoutDirection, LayoutKind, ScalarDomain};
use crate::ir::{OutsideBlock, OutsideKind, OutsidePort, ServedInstance};
use crate::syntax::ast::{Direction, EntityDecl, GenericArg, Item, Type};

/// The generated test, and the instance of the block in it: `runtime/outside.c`
/// takes both out of a message.
pub(crate) const HOST: &str = "SioxOutsideHost";
const INSTANCE: &str = "siox_block";

/// Where the block is in the design of the generated test.
pub(crate) fn block_path() -> String {
    format!("{HOST}.{INSTANCE}")
}

/// A block to be hosted: what is compiled, and the ports to connect.
pub(crate) struct Hosted {
    /// The source with the generated test after it.
    pub source: String,
    /// The entity's name; that of a generic one in another simulator has its
    /// arguments, `Fifo_8_16`.
    pub name: String,
    /// Its ports, and which are inputs.
    pub ports: Vec<(String, bool)>,
}

impl Hosted {
    /// Put the entity `top` of `source`, or its only one, in a generated test.
    /// A generic one is named with its arguments, `Fifo<8, DEPTH = 16>`.
    /// With `served` the design is a simulator of its own, which tools drive
    /// (siox-paper, `docs/co-simulation.md`), and else a block in another one.
    pub fn new(source: &str, top: Option<&str>, served: bool) -> Result<Self, String> {
        let mut sources = crate::diag::SourceMap::new();
        let file = sources.add("outside".to_owned(), source.to_owned());
        let (top, arguments) = match top {
            Some(top) => chosen(top)?,
            None => (None, Vec::new()),
        };
        let top = top.as_deref();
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
        // Inside another entity its steps would be statements beside each other.
        let test = |attr: &crate::syntax::ast::Attr| matches!(attr.name.segments.as_slice(), [name] if name.text == "test");
        if entity.attrs.iter().any(test) {
            return Err(format!(
                "`{name}` is a test, which drives itself; choose what it tests"
            ));
        }
        let bindings = bind(entity, &arguments)?;
        let mut ports = Vec::new();
        let (mut signals, mut connected) = (String::new(), String::new());
        for port in &entity.ports {
            let input = match port.dir {
                Some(Direction::In) => true,
                Some(Direction::Out) => false,
                Some(Direction::Inout) if served => false,
                Some(Direction::Inout) | None => {
                    let what = if served {
                        "a tool"
                    } else {
                        "another simulator"
                    };
                    return Err(format!(
                        "port `{}` of `{name}` goes both ways, which {what} cannot be given yet",
                        port.name.text
                    ));
                }
            };
            let mut of = port.ty.clone();
            crate::syntax::imports::substitute_type(&mut of, &bindings);
            let of = crate::syntax::pretty::type_str(&of);
            let port = &port.name.text;
            signals.push_str(&format!("    let {port}: {of};\n"));
            connected.push_str(&format!(" .{port} = {port},"));
            ports.push((port.clone(), input));
        }
        let connected = connected.trim_end_matches(',');
        let (mut applied, mut named) = (name.clone(), name.clone());
        if !arguments.is_empty() {
            let arguments: Vec<_> = (entity.params.params.iter())
                .map(|parameter| {
                    crate::syntax::pretty::generic_arg(&bindings[&parameter.name.text])
                })
                .collect();
            applied = format!("{name}<{}>", arguments.join(", "));
            let word = |c: char| c.is_ascii_alphanumeric();
            for part in arguments.iter().flat_map(|one| one.split(|c| !word(c))) {
                if !part.is_empty() {
                    named.push('_');
                    named.push_str(part);
                }
            }
        }
        let source = format!(
            "{source}\n#[test] entity {HOST} {{}}\nimpl {HOST} {{\n{signals}    \
             let {INSTANCE}: {applied} = {{{connected} }};\n}}\n"
        );
        Ok(Self {
            source,
            // A tool knows the design by the entity's name; a host may have
            // the entity with other arguments beside this one.
            name: if served { name.clone() } else { named },
            ports,
        })
    }

    /// The hosted block in the design of the generated test.
    pub fn block(&self, design: &crate::ir::Design) -> Result<OutsideBlock, String> {
        let ports = design.outside_ports(&block_path(), &self.ports)?;
        // VHDL and its `foo_bar` for `foo.bar` can make one name of two.
        let mut taken = std::collections::HashSet::new();
        for port in &ports {
            if !taken.insert(port.name.to_ascii_lowercase()) {
                return Err(format!(
                    "two ports are both `{}` for another simulator",
                    port.name
                ));
            }
        }
        Ok(OutsideBlock {
            name: self.name.clone(),
            ports,
            served: None,
        })
    }

    /// The block as a design that tools drive: `hierarchy` has its instances,
    /// and `declarations` their entities.
    pub fn served(
        &self,
        hierarchy: &crate::elab::Hierarchy,
        declarations: &crate::resolve::declarations::DeclarationIndex<'_>,
    ) -> OutsideBlock {
        let mut instances = Vec::new();
        let mut left: Vec<_> = (hierarchy.roots.iter())
            .map(|&root| (root, hierarchy.instance(root).name.clone()))
            .collect();
        while let Some((id, path)) = left.pop() {
            let instance = hierarchy.instance(id);
            for &child in &instance.children {
                left.push((child, format!("{path}.{}", hierarchy.instance(child).name)));
            }
            let declared = declarations.entity(instance.entity_id);
            let ports = (declared.into_iter().flat_map(|entity| &entity.ports))
                .map(|port| {
                    let direction = port.dir.map(|direction| match direction {
                        Direction::In => LayoutDirection::In,
                        Direction::Out => LayoutDirection::Out,
                        Direction::Inout => LayoutDirection::InOut,
                    });
                    (port.name.text.clone(), direction)
                })
                .collect();
            instances.push(ServedInstance {
                path,
                entity: instance.entity.clone(),
                ports,
            });
        }
        instances.sort_by(|one, other| one.path.cmp(&other.path));
        OutsideBlock {
            name: self.name.clone(),
            ports: Vec::new(),
            served: Some(instances),
        }
    }
}

/// What `--top` names: the entity, and its arguments.
fn chosen(top: &str) -> Result<(Option<String>, Vec<GenericArg>), String> {
    if !top.contains('<') {
        return Ok((Some(top.to_owned()), Vec::new()));
    }
    let mut sources = crate::diag::SourceMap::new();
    let text = format!("module top; struct Top {{ of: {top} }}");
    let file = sources.add("--top".to_owned(), text.clone());
    let mut errors = crate::diag::DiagnosticSink::default();
    let module = crate::syntax::parse_module(file, &text, &mut errors);
    let of = match module.items.as_slice() {
        [Item::Struct(structure)] if !errors.has_errors() => match structure.fields.as_slice() {
            [field] => Some(&field.ty),
            _ => None,
        },
        _ => None,
    };
    let (base, arguments) = match of {
        Some(Type::Generic { base, args, .. }) => (base.as_ref(), args.clone()),
        // `Fifo<8>` is read as a vector of that length.
        Some(Type::Indexed {
            base,
            index: Some(index),
            vector: true,
            ..
        }) => (
            base.as_ref(),
            vec![GenericArg::Positional(index.as_ref().clone())],
        ),
        _ => return Err(format!("`--top {top}` is no entity with its arguments")),
    };
    Ok((Some(crate::syntax::pretty::type_str(base)), arguments))
}

/// The argument for each parameter of `entity`, by its name.
fn bind(
    entity: &EntityDecl,
    arguments: &[GenericArg],
) -> Result<std::collections::HashMap<String, GenericArg>, String> {
    let name = &entity.name.text;
    let parameters: Vec<_> = (entity.params.params.iter())
        .map(|parameter| parameter.name.text.as_str())
        .collect();
    let mut bound = std::collections::HashMap::new();
    for (position, argument) in arguments.iter().enumerate() {
        let (of, argument) = match argument {
            GenericArg::Named { name, value } => (
                Some(name.text.as_str()),
                GenericArg::Positional(value.clone()),
            ),
            GenericArg::NamedType { name, ty } => (
                Some(name.text.as_str()),
                GenericArg::PositionalType(ty.clone()),
            ),
            argument => (parameters.get(position).copied(), argument.clone()),
        };
        match of.filter(|of| parameters.contains(of)) {
            Some(of) => drop(bound.insert(of.to_owned(), argument)),
            None => {
                return Err(format!(
                    "`{name}` has no parameter for an argument of --top"
                ))
            }
        }
    }
    if bound.len() < parameters.len() {
        return Err(format!(
            "`{name}` is generic; give --top its arguments, as in --top \"{name}<{}>\"",
            (parameters
                .iter()
                .map(|parameter| format!("{parameter} = ..")))
            .collect::<Vec<_>>()
            .join(", ")
        ));
    }
    Ok(bound)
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
pub(crate) fn vhdl_name(name: &str) -> String {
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

/// The enums of the ports of `block`, each with the name another language
/// gives it: `State`, or `other_State` where two have that name.
fn enums(block: &OutsideBlock) -> Vec<(String, &OutsidePort)> {
    let mut found: Vec<(String, &OutsidePort)> = Vec::new();
    for port in (block.ports.iter()).filter(|port| port.kind == OutsideKind::Enum) {
        if found.iter().any(|(_, known)| same_enum(known, port)) {
            continue;
        }
        let whole = enum_name(port).replace("::", "_");
        let name = enum_name(port).rsplit("::").next().unwrap_or(&whole);
        let taken = |name: &str| (found.iter()).any(|(known, _)| known.eq_ignore_ascii_case(name));
        let mut name = if taken(name) { whole } else { name.to_owned() };
        while taken(&name) {
            name.push_str("_2");
        }
        found.push((name, port));
    }
    found
}

fn enum_name(port: &OutsidePort) -> &str {
    match &port.layout.kind {
        LayoutKind::Scalar {
            domain: ScalarDomain::Enum(name),
            ..
        } => name,
        _ => "",
    }
}

fn same_enum(one: &OutsidePort, other: &OutsidePort) -> bool {
    enum_name(one) == enum_name(other)
}

/// The VHDL package with `enums`, and nothing if there are none.
fn vhdl_types(block: &OutsideBlock, enums: &[(String, &OutsidePort)]) -> String {
    if enums.is_empty() {
        return String::new();
    }
    let mut types = String::new();
    for (name, port) in enums {
        // VHDL has one `Run` and `RUN`, and no value named as a type beside it.
        let mut taken: Vec<String> =
            (enums.iter().map(|(name, _)| name.to_ascii_lowercase())).collect();
        let mut literals = Vec::new();
        for value in port.values.iter().map(|value| &value.name) {
            let lower = value.to_ascii_lowercase();
            literals.push(match value.starts_with('\'') {
                true => value.clone(),
                false if taken.contains(&lower) => format!("\\{value}\\"),
                false => vhdl_name(value),
            });
            taken.push(lower);
        }
        types.push_str(&format!(
            "  type {} is ({});\n",
            vhdl_name(name),
            literals.join(", ")
        ));
    }
    let package = vhdl_name(&format!("{}_types", block.name));
    format!("package {package} is\n{types}end package;\n\n")
}

fn vhdl_type(port: &OutsidePort, types: &str) -> String {
    match port.kind {
        OutsideKind::Enum => return types.to_owned(),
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
    let enums = enums(block);
    let package = vhdl_name(&format!("{}_types", block.name));
    let ports: Vec<_> = (block.ports.iter())
        .map(|port| {
            // Selected, since a port `state` hides the type `State`.
            let of = (enums.iter()).find(|(_, known)| same_enum(known, port));
            let of = of.map_or(String::new(), |(name, _)| {
                format!("work.{package}.{}", vhdl_name(name))
            });
            let direction = if port.input { "in" } else { "out" };
            format!(
                "    {} : {direction} {}",
                vhdl_name(&port.name),
                vhdl_type(port, &of)
            )
        })
        .collect();
    format!(
        "-- Written by sioxc. The Siox block `{}` for a VHDL simulation: load its\n\
         -- library as a VHPI plugin, which reads and drives these ports.\n\
         {types}library ieee;\nuse ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n\n\
         entity {name} is\n  port (\n{}\n  );\nend entity;\n\n\
         architecture siox of {name} is\n  \
         -- The plugin changes it for one more delta cycle.\n  \
         signal siox_again : bit;\nbegin\nend architecture;\n",
        block.name,
        ports.join(";\n"),
        types = vhdl_types(block, &enums),
    )
}

/// The words Verilog-2005 and SystemVerilog-2017 do not allow as a name.
const VERILOG_WORDS: &str = "accept_on alias always always_comb always_ff always_latch and assert \
    assign assume automatic before begin bind bins binsof bit break buf bufif0 bufif1 byte case \
    casex casez cell chandle checker class clocking cmos config const constraint context continue \
    cover covergroup coverpoint cross deassign default defparam design disable dist do edge else \
    end endcase endchecker endclass endclocking endconfig endfunction endgenerate endgroup \
    endinterface endmodule endpackage endprimitive endprogram endproperty endsequence endspecify \
    endtable endtask enum event eventually expect export extends extern final first_match for \
    force foreach forever fork forkjoin function generate genvar global highz0 highz1 if iff \
    ifnone ignore_bins illegal_bins implements implies import incdir include initial inout input \
    inside instance int integer interconnect interface intersect join join_any join_none large \
    let liblist library local localparam logic longint macromodule matches medium modport module \
    nand negedge nettype new nexttime nmos nor noshowcancelled not notif0 notif1 null or output \
    package packed parameter pmos posedge primitive priority program property protected pull0 \
    pull1 pulldown pullup pulsestyle_ondetect pulsestyle_onevent pure rand randc randcase \
    randsequence rcmos real realtime ref reg reject_on release repeat restrict return rnmos rpmos \
    rtran rtranif0 rtranif1 s_always s_eventually s_nexttime s_until s_until_with scalared \
    sequence shortint shortreal showcancelled signed small soft solve specify specparam static \
    string strong strong0 strong1 struct super supply0 supply1 sync_accept_on sync_reject_on \
    table tagged task this throughout time timeprecision timeunit tran tranif0 tranif1 tri tri0 \
    tri1 triand trior trireg type typedef union unique unique0 unsigned until until_with untyped \
    use uwire var vectored virtual void wait wait_order wand weak weak0 weak1 while wildcard wire \
    with within wor xnor xor";

/// `name` as a Verilog identifier, an escaped one where a plain one cannot be.
fn verilog_name(name: &str) -> String {
    let plain = name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !VERILOG_WORDS.split_whitespace().any(|word| word == name);
    if plain {
        name.to_owned()
    } else {
        format!("\\{name} ")
    }
}

/// The Verilog module that stands for `block`. It calls the library when an
/// input changed, and assigns the outputs with `<=`.
pub fn verilog_shell(block: &OutsideBlock) -> String {
    let (mut ports, mut next) = (Vec::new(), String::new());
    let (mut arguments, mut assigned) = (Vec::new(), String::new());
    let mut changes = vec!["siox_again".to_owned()];
    for port in &block.ports {
        let name = verilog_name(&port.name);
        let of = match (port.kind, port.bounds) {
            (OutsideKind::Real, _) => "real ".to_owned(),
            (OutsideKind::Integer, _) => "signed [63:0] ".to_owned(),
            (OutsideKind::Enum, _) => {
                let (bits, signed) = port.number_bits();
                format!("{}[{}:0] ", if signed { "signed " } else { "" }, bits - 1)
            }
            (_, None) => String::new(),
            (_, Some((left, right))) => {
                let signed = matches!(&port.layout.kind, LayoutKind::Packed { signed: true, .. });
                let signed = if signed { "signed " } else { "" };
                format!("{signed}[{left}:{right}] ")
            }
        };
        if port.input {
            ports.push(format!("  input {of}{name}"));
            changes.push(name.clone());
            arguments.push(name);
        } else {
            let register = if port.kind == OutsideKind::Real {
                ""
            } else {
                "reg "
            };
            let given = verilog_name(&format!("siox_next_{}", port.name));
            ports.push(format!("  output {register}{of}{name}"));
            next.push_str(&format!("  {register}{of}{given};\n"));
            assigned.push_str(&format!("    {name} <= {given};\n"));
            arguments.push(given);
        }
    }
    arguments.push("siox_next_again".to_owned());
    // The values of each enum, for the module that connects this one.
    let mut names: Vec<_> = block.ports.iter().map(|port| port.name.clone()).collect();
    let mut values = String::new();
    for (name, port) in enums(block) {
        let (bits, signed) = port.number_bits();
        let signed = if signed { "signed " } else { "" };
        for value in &port.values {
            let named = format!("{name}_{}", value.name.trim_matches('\''));
            if !names.contains(&named) {
                values.push_str(&format!(
                    "  localparam {signed}[{}:0] {} = {};\n",
                    bits - 1,
                    verilog_name(&named),
                    value.number
                ));
                names.push(named);
            }
        }
    }
    format!(
        "// Written by sioxc. The Siox block `{name}` for a Verilog simulation, which\n\
         // loads its library.\n\
         module {name} (\n{ports}\n);\n{values}\
         \x20 reg siox_again = 0;\n  reg siox_next_again = 0;\n{next}\
         \x20 always begin\n    $siox_{name}({arguments});\n{assigned}\
         \x20   siox_again <= siox_next_again;\n    @({changes});\n  end\nendmodule\n",
        name = block.name,
        ports = ports.join(",\n"),
        arguments = arguments.join(", "),
        changes = changes.join(" or "),
    )
}
