use baml_test_support::compile_source;
use bex_vm_types::{Object, TyTemplate, types::Program};

fn for_ty_head_name<'a>(program: &'a Program, pat: &TyTemplate) -> Option<&'a str> {
    let (TyTemplate::Class(head, ..) | TyTemplate::Enum(head, ..)) = pat else {
        return None;
    };
    program.objects.iter().find_map(|object| match object {
        Object::Class(class) if class.type_tag == head.tag() => Some(class.path.name.as_str()),
        Object::Enum(enm) if enm.type_tag == head.tag() => Some(enm.path.name.as_str()),
        _ => None,
    })
}

fn impl_methods(program: &Program, iface: &str, for_type: &str) -> Vec<(String, String)> {
    let rule = program
        .packages
        .iter()
        .flat_map(|pkg| pkg.impl_rules.values().flatten())
        .filter(|rule| {
            program.objects[rule.interface_head]
                .as_interface()
                .is_some_and(|def| def.path.name.as_str() == iface)
        })
        .find(|rule| for_ty_head_name(program, &rule.for_ty_pattern) == Some(for_type))
        .unwrap_or_else(|| panic!("no `{for_type} implements {iface}` rule baked"));
    rule.methods
        .iter()
        .map(|(name, method)| {
            let fqn = match &program.objects[method.fqn] {
                Object::Function(f) => f.name(),
                other => panic!("method callee is not a Function: {other:?}"),
            };
            (name.as_str().to_string(), fqn)
        })
        .collect()
}

#[test]
fn impl_rule_methods_are_provided_only() {
    let program = compile_source(
        r#"
        interface Greeter {
            function greet(self) -> string throws never
            function greet_loud(self) -> string throws never { return self.greet() }
        }
        class Dog {
            implements Greeter {
                function greet(self) -> string { return "woof" }
            }
        }
        "#,
    );

    let methods = impl_methods(&program, "Greeter", "Dog");
    assert!(
        methods.iter().any(|(m, _)| m == "greet"),
        "provided method missing: {methods:?}"
    );
    assert!(
        !methods.iter().any(|(m, _)| m == "greet_loud"),
        "adopted default must not be baked into the rule table: {methods:?}"
    );
    let iface = program
        .objects
        .iter()
        .find_map(|object| match object {
            Object::Interface(def) if def.path.name.as_str() == "Greeter" => Some(def),
            _ => None,
        })
        .expect("Greeter pooled");
    let greet_loud = iface
        .methods
        .iter()
        .find(|m| m.name.as_str() == "greet_loud")
        .expect("greet_loud declared");
    assert!(
        greet_loud.default.is_some(),
        "interface must carry its default body for resolution-time adoption"
    );
}

#[test]
fn impl_rule_provided_method_shadows_interface_default() {
    let program = compile_source(
        r#"
        interface Greeter {
            function greet(self) -> string throws never
            function greet_loud(self) -> string throws never { return self.greet() }
        }
        class Cat {
            implements Greeter {
                function greet(self) -> string { return "meow" }
                function greet_loud(self) -> string { return "MEOW" }
            }
        }
        "#,
    );

    let methods = impl_methods(&program, "Greeter", "Cat");
    let (_, greet_loud_fqn) = methods
        .iter()
        .find(|(m, _)| m == "greet_loud")
        .expect("greet_loud recorded");
    assert!(
        greet_loud_fqn.contains("Cat"),
        "provided method should win: greet_loud FQN should be Cat's, got {greet_loud_fqn:?}"
    );
}
