//! Conditional compilation, exactly as rustc: `#[cfg(predicate)]` removes the
//! item, implementation member or statement it is on when the predicate is
//! false, `cfg!(predicate)` is the predicate's `Bool`, and `sioxc --cfg
//! 'feature="fast"'` sets an option. A predicate is `name`, `name = "value"`,
//! `all(..)`, `any(..)` or `not(..)`. Removed code must still parse but is
//! never resolved or checked. Wafer passes each enabled Cargo-style feature
//! as `--cfg feature="name"`; the host's `--print cfg` facts are always set.

use std::collections::HashSet;

/// The set options: bare names (`unix`) and name/value pairs
/// (`feature="fast"`; one name may carry many values).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CfgSet {
    options: HashSet<(String, Option<String>)>,
}

impl CfgSet {
    /// Add one option written as rustc's `--cfg` takes it: `name` or
    /// `name="value"`.
    pub fn insert(&mut self, spec: &str) -> Result<(), String> {
        let (name, value) = match spec.split_once('=') {
            Some((name, value)) => {
                let value = value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .filter(|value| !value.contains('"'))
                    .ok_or_else(|| {
                        format!("invalid `--cfg` value in `{spec}`: write `name=\"value\"`")
                    })?;
                (name, Some(value.to_string()))
            }
            None => (spec, None),
        };
        let identifier = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !identifier {
            return Err(format!(
                "invalid `--cfg` name in `{spec}`: a cfg name is an identifier"
            ));
        }
        self.options.insert((name.to_string(), value));
        Ok(())
    }

    /// Whether `name` (with `value`, when given) is set.
    pub fn contains(&self, name: &str, value: Option<&str>) -> bool {
        self.options
            .contains(&(name.to_string(), value.map(str::to_string)))
    }
}

#[cfg(test)]
mod tests {
    use super::CfgSet;

    #[test]
    fn options_are_names_or_quoted_name_value_pairs() {
        let mut set = CfgSet::default();
        set.insert("unix").unwrap();
        set.insert("feature=\"fast\"").unwrap();
        set.insert("feature=\"wide\"").unwrap();
        assert!(set.contains("unix", None));
        assert!(set.contains("feature", Some("fast")) && set.contains("feature", Some("wide")));
        assert!(!set.contains("feature", None) && !set.contains("feature", Some("slow")));
        assert!(set.insert("feature=fast").is_err());
        assert!(set.insert("1st").is_err());
        assert!(set.insert("").is_err());
    }
}
