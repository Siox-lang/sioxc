//! `vec` proposal, phase 5: growth belongs to `Vec<T>`. A `T[]` takes its
//! length from its value, so `push` onto one and `read<T[]>` are reported,
//! pointing at `Vec<T>`; `Vec` is in the prelude.

use siox::compiler::{CompileRequest, Compiler, Emit, SourceInput};

fn check(name: &str, source: &str) -> String {
    let path = std::env::temp_dir().join(format!("siox_vec5_{name}.siox"));
    Compiler::new(concat!(env!("CARGO_MANIFEST_DIR"), "/std"))
        .compile(CompileRequest::new(
            SourceInput::memory(path, source.to_string()),
            Emit::Metadata,
        ))
        .render_diagnostics()
}

#[test]
fn a_t_array_cannot_grow() {
    let text = check(
        "grow",
        "module m;\n\
         fn grow(xs: integer[]) { xs.push(3); }\n\
         #[test] entity T {}\n\
         impl T { process {\n\
             let xs: integer[];\n\
             xs.push(3);\n\
             let ys: Vec<integer> = xs;\n\
             ys.push(3);\n\
             let words: unsigned<16>[] = read<unsigned<16>[]>(\"w.bin\");\n\
             let text: Char[] = read<Char[]>(\"t.txt\");\n\
         } }\n",
    );
    assert!(text.contains("`integer[]` cannot grow"), "{text}");
    assert!(
        text.contains("`integer[]` takes its length from its value, and `xs` has none"),
        "{text}"
    );
    assert!(text.contains("declare it `Vec<integer>`"), "{text}");
    assert!(
        text.contains("`read<unsigned<16>[]>` cannot hold a file of any length"),
        "{text}"
    );
    assert!(text.contains("`read<Vec<unsigned<16>>>(path)`"), "{text}");
    assert!(text.contains("read text as `read<String>(path)`"), "{text}");
    // The local's and the parameter's; the `Vec`'s push is fine.
    assert_eq!(text.matches("cannot grow").count(), 2, "{text}");
}
