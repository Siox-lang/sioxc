//! `to_string()` (alloc proposal, step 3): std's `ToString` is a blanket
//! impl (`impl<T> ToString for T`), so every value has it, rendering as
//! `print!("{}", x)` does. Blanket impls are every type's under the owner
//! `*`, behind a type's own method of the same name.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};
use std::process::Command;

fn run(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("siox_to_string_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let binary = dir.join(name);
    let compilation = Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std")).compile(
        CompileRequest::new(
            SourceInput::memory(dir.join(format!("{name}.siox")), source.to_string()),
            Emit::TestExecutable,
        )
        .with_output(&binary),
    );
    assert!(
        compilation.succeeded(),
        "{}",
        compilation.render_diagnostics()
    );
    let output = Command::new(&binary).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn every_value_has_to_string() {
    let out = run(
        "values",
        r#"module m;
use std::bits::unsigned;
use std::logic::Logic;
use std::fmt::{Display, Formatter};
struct P { pub x: integer, pub y: integer }
impl Display for P {
    fn fmt(f: Formatter) { write!(f, "({}, {})", self.x, self.y); }
}
struct Named { pub id: integer }
impl Named {
    pub fn to_string() -> String { return format!("named {}", self.id); }
}
enum Mode { Idle, Run }
#[test] entity Tb {}
impl Tb { process {
    let n: integer = -42;
    let u: unsigned<8> = 7;
    let w: [Char; 3] = "abc";
    let a: [integer; 2] = [4, 5];
    let l: Logic = '1';
    let v: Vec<integer> = [1, 2];
    v.push(3);
    let all: String = n.to_string();
    all.push_str(" ");
    all.push_str(u.to_string());
    print!("<{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}>\n",
        all, P { .x = 1, .y = 2 }.to_string(), w.to_string(), a.to_string(),
        "lit".to_string(), l.to_string(), Mode::Run.to_string(), v.to_string(),
        2.5.to_string(), true.to_string(), Named { .id = 9 }.to_string());
} }
"#,
    );
    assert!(
        out.contains("<-42 7|(1, 2)|abc|[4, 5]|lit|'1'|Run|[1, 2, 3]|2.5|true|named 9>"),
        "{out}"
    );
}

#[test]
fn a_user_blanket_impl_covers_every_type() {
    let out = run(
        "blanket",
        r#"module m;
use std::bits::unsigned;
trait Tagged {
    fn tag() -> integer;
}
impl<T> Tagged for T {
    fn tag() -> integer { return 7; }
}
#[test] entity Tb {}
impl Tb { process {
    let u: unsigned<4> = 3;
    print!("<{} {} {}>\n", u.tag(), 5.tag(), "x".tag());
} }
"#,
    );
    assert!(out.contains("<7 7 7>"), "{out}");
}
