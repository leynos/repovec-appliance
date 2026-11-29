//! An external crate cannot call `Caller::for_test` without `test-support`.

fn main() {
    let _caller = repovec_mcpd::application::Caller::for_test("alice");
}
