#![cfg(feature = "llvm")]

//! Lowering registries select implementations by resolved owner identity:
//! two `Foo`s from different modules, each with a same-named inherent method,
//! static associated function, trait impl, inherited trait default and
//! operator impl, lower to their own bodies in hardware and in a testbench
//! process, under renamed imports and in either module order.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn provider(module: &str, offset: i64, tag_override: bool) -> String {
    let tag = if tag_override {
        format!("static fn tag() -> integer {{ return {}; }}", 7 + offset)
    } else {
        String::new()
    };
    format!(
        "module {module};
         use shared::Meter;
         use std::ops::{{Add, BinaryOperator}};
         pub struct Foo {{ pub value: integer }}
         impl Foo {{
             pub fn get() -> integer {{ return self.value + {offset}; }}
             pub static fn make() -> integer {{ return {offset} * 10; }}
         }}
         impl Meter for Foo {{
             fn measure() -> integer {{ return self.value * {scale}; }}
             {tag}
         }}
         pub trait Local {{ fn local() -> integer; }}
         impl Local for Foo {{ fn local() -> integer {{ return {local}; }} }}
         impl Add<Foo, integer> for Foo {{
             fn add(rhs: Foo) -> integer {{ return self.value + rhs.value + {op}; }}
         }}
         impl BinaryOperator<\"mix\", Foo, integer> for Foo {{
             attr precedence = 45;
             fn apply(rhs: Foo) -> integer {{ return self.value * rhs.value + {op}; }}
         }}",
        scale = offset + 1,
        local = offset + 4,
        op = offset * 100,
    )
}

#[test]
fn namesake_owners_lower_their_own_implementations_natively() {
    let directory = std::env::temp_dir().join(format!(
        "siox-lowering-registry-identity-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("shared.siox"),
        "module shared;
         pub trait Meter {
             fn measure() -> integer;
             static fn tag() -> integer { return 7; }
         }",
    )
    .unwrap();
    std::fs::write(directory.join("left.siox"), provider("left", 1, false)).unwrap();
    std::fs::write(directory.join("right.siox"), provider("right", 2, true)).unwrap();
    // left value 3, right value 7: get = value+offset, make = offset*10,
    // measure = value*(offset+1), tag 7 (default) / 9 (override),
    // local = offset+4, a + a = 2*value + offset*100, a mix a = value^2 + offset*100.
    let checks = "get_a == 4 and get_b == 9 and make_a == 10 and make_b == 20 \
        and measure_a == 6 and measure_b == 21 and tag_a == 7 and tag_b == 9 \
        and local_a == 5 and local_b == 6 and add_a == 106 and add_b == 214 \
        and mix_a == 109 and mix_b == 249";
    for reversed in [false, true] {
        let imports = if reversed {
            "use Bar = right::Foo; use left::Foo;"
        } else {
            "use left::Foo; use Bar = right::Foo;"
        };
        let outputs = ["get", "make", "measure", "tag", "local", "add", "mix"]
            .iter()
            .flat_map(|name| [format!("{name}_a"), format!("{name}_b")])
            .collect::<Vec<_>>();
        let ports = outputs
            .iter()
            .map(|name| format!("{name}: integer out"))
            .collect::<Vec<_>>()
            .join(", ");
        let reads = checks
            .split(" and ")
            .map(|check| format!("dut.{check}"))
            .collect::<Vec<_>>()
            .join(" and ");
        let text = format!(
            r#"module lowering_registry_identity;
{imports}
entity Dut {{ a: Foo in, b: Bar in, {ports} }}
impl Dut {{
    get_a = a.get(); get_b = b.get();
    make_a = Foo::make(); make_b = right::Foo::make();
    measure_a = a.measure(); measure_b = b.measure();
    tag_a = Foo::tag(); tag_b = Bar::tag();
    local_a = a.local(); local_b = b.local();
    add_a = a + a; add_b = b + b;
    mix_a = a mix a; mix_b = b mix b;
}}
#[test] entity Probe {{}}
impl Probe {{
    let a: left::Foo = {{ .value = 3 }};
    let b: Bar = {{ .value = 7 }};
    let dut: Dut = {{ .a = a, .b = b }};
    process {{
        let get_a: integer = a.get(); let get_b: integer = b.get();
        let make_a: integer = left::Foo::make(); let make_b: integer = Bar::make();
        let measure_a: integer = a.measure(); let measure_b: integer = b.measure();
        let tag_a: integer = left::Foo::tag(); let tag_b: integer = right::Foo::tag();
        let local_a: integer = a.local(); let local_b: integer = b.local();
        let add_a: integer = a + a; let add_b: integer = b + b;
        let mix_a: integer = a mix a; let mix_b: integer = b mix b;
        assert!({checks});
        await 1ns;
        assert!({reads});
    }}
}}"#
        );
        let binary = directory.join(format!("{reversed}.bin"));
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("input.siox"), &text),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained artifact: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let output = std::process::Command::new(&binary).output().unwrap();
        assert!(
            output.status.success(),
            "reversed={reversed}\n{}\n{}\nretained artifact: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display()
        );
    }
    std::fs::remove_dir_all(directory).unwrap();
}

/// A testbench local declared through a view (`let w: Wire Tap;`) finds the
/// view's methods by the view and backing identities, never by a leaf
/// spelling shared with another module's `Wire`/`Tap`.
#[test]
fn namesake_views_select_their_own_methods_in_a_testbench() {
    let directory = std::env::temp_dir().join(format!(
        "siox-lowering-registry-views-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    for (module, offset) in [("left", 1), ("right", 2)] {
        std::fs::write(
            directory.join(format!("{module}.siox")),
            format!(
                "module {module};
                 pub struct Wire {{ pub data: integer }}
                 pub view Tap for Wire {{ data out }}
                 impl Wire Tap {{
                     pub fn put(v: integer) {{ self.data = v + {offset}; }}
                     pub fn read() -> integer {{ return self.data * {offset}; }}
                 }}"
            ),
        )
        .unwrap();
    }
    for reversed in [false, true] {
        let imports = if reversed {
            "use R = right::Wire; use RT = right::Tap; use left::Wire; use left::Tap;"
        } else {
            "use left::Wire; use left::Tap; use R = right::Wire; use RT = right::Tap;"
        };
        let text = format!(
            r#"module lowering_registry_views;
{imports}
#[test] entity Probe {{}}
impl Probe {{
    process {{
        let a: Wire Tap;
        let b: R RT;
        a.put(5);
        b.put(5);
        let read_a: integer = a.read();
        let read_b: integer = b.read();
        assert!(read_a == 6 and read_b == 14);
    }}
}}"#
        );
        let binary = directory.join(format!("views-{reversed}.bin"));
        let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
            CompileRequest::new(
                SourceInput::memory(directory.join("views.siox"), &text),
                Emit::TestExecutable,
            )
            .with_output(&binary),
        );
        assert!(
            compilation.succeeded(),
            "{}\n{:?}\nretained artifact: {}",
            compilation.render_diagnostics(),
            compilation.failure,
            directory.display()
        );
        let output = std::process::Command::new(&binary).output().unwrap();
        assert!(
            output.status.success(),
            "reversed={reversed}\n{}\n{}\nretained artifact: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            directory.display()
        );
    }
    std::fs::remove_dir_all(directory).unwrap();
}
