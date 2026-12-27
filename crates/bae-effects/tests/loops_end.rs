//! The rule for what others write (`bae_plugin`'s `loops`) holds for the effects BAE has in the same
//! form: each of their loops has a limit that is found. One that is too strict for those is too
//! strict for everybody.

use bae_effects::{Implementation, builtins};

#[test]
fn every_loop_has_a_limit_that_is_found() {
    let (mut effects, mut faults) = (0, String::new());
    for builtin in builtins() {
        if let Implementation::Declarative(effect) = &builtin.implementation {
            effects += 1;
            for fault in effect.check_loops() {
                faults += &format!("{}: {fault}\n", builtin.info.match_name);
            }
        }
    }
    assert!(effects > 30, "{effects}");
    assert!(faults.is_empty(), "of {effects} effects:\n{faults}");
}
