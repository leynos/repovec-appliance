//! An external crate cannot call the crate-private `Caller::admitted`.

fn main() {
    let _caller = repovec_mcpd::application::Caller::admitted("alice");
}
