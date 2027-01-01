//! A design that another simulator hosts: the block and its ports, as the
//! runtime (`runtime/outside.c`) and the host's language know them.

use super::*;

/// How a port's value is handed to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutsideKind {
    /// A character for each element, of those in [`OutsidePort::symbols`].
    Symbols,
    /// A signed whole number.
    Integer,
    /// The bits of an f64.
    Real,
    /// One of [`OutsidePort::values`].
    Enum,
}

/// One port of a hosted block: a value that is one signal. A port that is a
/// struct gives one for each of its fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsidePort {
    /// As the host names it, `bus_valid` for the field `valid` of `bus`.
    pub name: String,
    /// Whether the host gives the value.
    pub input: bool,
    /// How the value is handed over.
    pub kind: OutsideKind,
    /// The signal with the value.
    pub signal: SignalId,
    /// The signal with the higher bits of each element's code.
    pub companion: Option<SignalId>,
    /// How many elements there are.
    pub elements: u32,
    /// The bits each has in `signal`.
    pub field: u32,
    /// The labels of the highest and the lowest element of a vector.
    pub bounds: Option<(i64, i64)>,
    /// The character of each code; `?` for a code no variant has.
    pub symbols: String,
    /// The values of an enum, by their codes.
    pub values: Vec<OutsideValue>,
    /// What the value is, for the host's declaration of the port.
    pub layout: SourceLayout,
}

/// A value of an enum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsideValue {
    /// What is stored for it.
    pub code: u64,
    /// Its number in the source.
    pub number: i64,
    /// Its name.
    pub name: String,
    /// Whether it is what an unset value of the enum is.
    pub default: bool,
}

impl OutsidePort {
    /// The bits the numbers of its values need, and whether one is negative.
    pub fn number_bits(&self) -> (u32, bool) {
        let numbers = || self.values.iter().map(|value| value.number);
        let signed = numbers().any(|number| number < 0);
        let bits = |number: i64| 64 - (number ^ (number >> 63)).leading_zeros();
        let most = numbers().map(bits).max().unwrap_or(0) + u32::from(signed);
        (most.max(1), signed)
    }
}

/// A block another simulator hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutsideBlock {
    /// The entity's name.
    pub name: String,
    /// What the host connects, in the order of the declaration.
    pub ports: Vec<OutsidePort>,
    /// Where the design is a simulator of its own, which tools drive: its
    /// instances.
    pub served: Option<Vec<ServedInstance>>,
}

/// An instance of a design that tools drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServedInstance {
    /// Its path in the hierarchy.
    pub path: String,
    /// The name of its entity.
    pub entity: String,
    /// The ports as they are declared, and which way each goes; none where a
    /// view says it of each field.
    pub ports: Vec<(String, Option<LayoutDirection>)>,
}

impl Design {
    /// The ports of the block at `path`, declared as `ports`: each its name
    /// and whether it is an input. The error says which port has a type that
    /// cannot be handed over.
    pub fn outside_ports(
        &self,
        path: &str,
        ports: &[(String, bool)],
    ) -> Result<Vec<OutsidePort>, String> {
        let mut out = Vec::new();
        for (name, input) in ports {
            let unknown = || format!("port `{name}` has no known type");
            let path = format!("{path}.{name}");
            let layout = self.source_layouts.get(&path).ok_or_else(unknown)?;
            self.outside_leaves(layout, (&path, name), *input, &mut out)?;
        }
        Ok(out)
    }

    fn outside_leaves(
        &self,
        layout: &SourceLayout,
        (path, name): (&str, &str),
        input: bool,
        out: &mut Vec<OutsidePort>,
    ) -> Result<(), String> {
        let refused = |what: &str| {
            Err(format!(
                "port `{name}` is {what}, which another simulator cannot be given yet"
            ))
        };
        let mut values = Vec::new();
        let (kind, elements, field, bounds, symbols) = match &layout.kind {
            LayoutKind::Struct {
                view: None,
                fields,
                overlay: false,
                ..
            } => {
                for part in fields {
                    let path = format!("{path}.{}", part.name);
                    let name = format!("{name}_{}", part.name);
                    self.outside_leaves(&part.layout, (&path, &name), input, out)?;
                }
                return Ok(());
            }
            LayoutKind::Struct { view: Some(_), .. } => return refused("a view"),
            LayoutKind::Scalar { width, domain, .. } => match domain {
                ScalarDomain::Integer | ScalarDomain::Natural => {
                    (OutsideKind::Integer, 1, *width, None, String::new())
                }
                ScalarDomain::Real => (OutsideKind::Real, 1, *width, None, String::new()),
                ScalarDomain::Enum(of) => match self.outside_symbols(of) {
                    Some(symbols) => (OutsideKind::Symbols, 1, *width, None, symbols),
                    None => {
                        let named = self.enum_syms.get(of).into_iter().flatten();
                        let numbers = self.enum_numbers.get(of);
                        values = named
                            .map(|(&code, name)| {
                                let number = numbers.and_then(|numbers| numbers.get(&code));
                                OutsideValue {
                                    code,
                                    number: *number.unwrap_or(&code) as i64,
                                    name: name.clone(),
                                    default: self.new_defaults.get(of) == Some(&code),
                                }
                            })
                            .collect();
                        values.sort_unstable_by_key(|value| value.code);
                        if values.is_empty() || *width > 64 {
                            return refused("an enum of this form");
                        }
                        (OutsideKind::Enum, 1, *width, None, String::new())
                    }
                },
                _ => return refused("a value of this type"),
            },
            LayoutKind::Packed {
                width,
                field,
                range: Some(range),
                element_enum: Some(of),
                element: None,
                ..
            } if *width > 0 => {
                let Some(symbols) = self.outside_symbols(of) else {
                    return refused("an array of an enum");
                };
                let elements = width / field;
                let bounds = (range.label_of_bit(elements - 1), range.label_of_bit(0));
                (
                    OutsideKind::Symbols,
                    elements,
                    *field,
                    Some(bounds),
                    symbols,
                )
            }
            _ => return refused("an array or a value of this type"),
        };
        let Some(signal) = self.signals.iter().position(|signal| signal.path == path) else {
            return refused("no single signal");
        };
        let companion = self.meta_of.get(&(signal as u32)).copied();
        out.push(OutsidePort {
            name: name.to_owned(),
            input,
            kind,
            signal: self.stored(SignalId(signal as u32)),
            companion: companion.map(|id| self.stored(SignalId(id))),
            elements,
            field,
            bounds,
            symbols,
            values,
            layout: layout.clone(),
        });
        Ok(())
    }

    /// The character of each code of an enum whose values a host's logic or
    /// truth value has: one of character literals, or of two values.
    pub(crate) fn outside_symbols(&self, name: &str) -> Option<String> {
        let variants = self.enum_syms.get(name)?;
        let last = *variants.keys().max()?;
        let character = |symbol: &str| {
            let mut inner = symbol.strip_prefix('\'')?.strip_suffix('\'')?.chars();
            inner.next().filter(|_| inner.next().is_none())
        };
        if variants.values().all(|symbol| character(symbol).is_some()) {
            let known = |code| variants.get(&code).and_then(|symbol| character(symbol));
            return Some((0..=last).map(|code| known(code).unwrap_or('?')).collect());
        }
        // A truth value: `false` and `true`, by their codes.
        let truth = |code, text: &str| {
            variants
                .get(&code)
                .is_some_and(|v| v.eq_ignore_ascii_case(text))
        };
        (last == 1 && truth(0, "false") && truth(1, "true")).then(|| "FT".to_owned())
    }
}
