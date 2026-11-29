//! An external crate cannot build a `Caller` with a struct literal.

fn main() {
    let _caller = repovec_mcpd::application::Caller {
        subject: "alice".to_owned(),
    };
}
