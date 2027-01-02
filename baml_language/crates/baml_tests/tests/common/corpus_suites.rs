//! Shared manifest of `baml_src` and `native_baml_src` corpus suites run by
//! both [`cranelift_e2e.rs`] and [`wasm_e2e.rs`].
//!
//! Keeping a single table ensures that every new corpus suite added for
//! Cranelift automatically runs on the WebAssembly backend too, unless a
//! specific test has an explicit, documented `wasm_excludes` entry.

/// Invokes `$emit!` with every shared corpus suite.
///
/// Each entry has the form:
/// ```ignore
/// test_fn_ident:
///     root = "baml_src" | "native_baml_src",
///     suite = "suite_name",
///     files = [ ... ],
///     excludes = [ ... ],            // shared excludes (Cranelift + WASM)
///     cranelift_excludes = [ ... ],  // Cranelift-only excludes
///     wasm_excludes = [ ... ],       // WASM-only excludes
///     cranelift_envs = [ ... ],      // extra env vars for Cranelift
/// ```
macro_rules! for_each_corpus_suite {
    ($emit:ident) => {
        $emit! {
            e2e_baml_suite_filesystem:
                root = "baml_src",
                suite = "filesystem",
                files = [
                    "fs/fs.baml",
                    "fs/installation.baml",
                    "fs/same_on_all_targets.baml",
                    "glob/glob.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                // Node.js has no advisory file locks (documented on `baml.fs.lock`),
                // and wasm has no `baml.sys.shell`, which makes the files that the
                // `glob_scan_*` tests look for. `same_on_all_targets.baml` scans too.
                wasm_excludes = [
                    "*glob_scan_*",
                    "*install_held_lock_*",
                    "*install_closed_lock_*",
                    "*install_lock_file_*",
                    "*install_atomic_replacement_*",
                ],
                cranelift_envs = [];

            e2e_baml_suite_reflect_type_of:
                root = "baml_src",
                suite = "reflect_type_of",
                files = ["reflect_type_of/reflect_type_of.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_type_of_generic:
                root = "baml_src",
                suite = "reflect_type_of_generic",
                files = ["reflect_type_of_generic/reflect_type_of_generic.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_type_kinds:
                root = "baml_src",
                suite = "type_kinds",
                files = ["type_kinds/type_kinds.baml"],
                excludes = [
                    "*runtime_package_*",
                    "*enum_rebuilt_from_reflected_rows_keeps_skip*",
                    "*nested_views_of_a_runtime_type_keep_its_definitions*",
                    "*map_key_type_view_keeps_runtime_definitions*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_type_method:
                root = "baml_src",
                suite = "reflect_type_method",
                files = [
                    "reflect_type_method/reflect_type_method.baml",
                    "reflect_type_method/models/models.baml",
                ],
                excludes = ["*class.Builder.type()*"],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_instantiate:
                root = "baml_src",
                suite = "reflect_instantiate",
                files = ["reflect_instantiate/reflect_instantiate.baml"],
                excludes = [
                    "*instantiate builds a class created at runtime*",
                    "*value_of works on an enum created at runtime*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_shadowing:
                root = "baml_src",
                suite = "reflect_shadowing",
                files = ["reflect_shadowing/main.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_tuples_reflection:
                root = "baml_src",
                suite = "tuples_reflection",
                files = [
                    "tuples/reflection.baml",
                    "spec_support/spec_support.baml",
                ],
                excludes = [
                    "*tuple_to_baml_spells_nested_runtime_classes*",
                    "*witness_*",
                    "*non_equivalent_same_name_classes_in_tuple_slots_fail_before_render*",
                    "*equivalent_same_name_classes_behind_tuple_fields_still_render*",
                    "*open_interface_in_a_tuple_slot_is_rejected*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_tuples:
                root = "baml_src",
                suite = "tuples",
                files = [
                    "tuples/tuples.baml",
                    "tuples/patterns.baml",
                    "tuples/recursive_aliases.baml",
                    "tuples/element_tests.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_list_map_spread:
                root = "baml_src",
                suite = "list_map_spread",
                files = ["list_map_spread/list_map_spread.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_escape:
                root = "baml_src",
                suite = "escape",
                files = ["escape/escape.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_optional_chain_once:
                root = "baml_src",
                suite = "optional_chain_once",
                files = ["optional_chain_once/once.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_match_guard_writes:
                root = "baml_src",
                suite = "match_guard_writes",
                files = ["match_guard_writes/guard_writes.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_type_reflection:
                root = "baml_src",
                suite = "type_reflection",
                files = ["type_reflection/type_reflection.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_call_any_and_signature:
                root = "baml_src",
                suite = "reflect_call_any_phase1",
                files = [
                    "reflect_call_any_phase1/call_any_absent_optional_fires_callee_default/call_any_absent_optional_fires_callee_default.baml",
                    "reflect_call_any_phase1/call_any_accepts_a_value_of_a_literal_type/call_any_accepts_a_value_of_a_literal_type.baml",
                    "reflect_call_any_phase1/call_any_accepts_a_variant_of_its_variant_type/call_any_accepts_a_variant_of_its_variant_type.baml",
                    "reflect_call_any_phase1/call_any_bound_method_callee/call_any_bound_method_callee.baml",
                    "reflect_call_any_phase1/call_any_dispatches_named_args/call_any_dispatches_named_args.baml",
                    "reflect_call_any_phase1/call_any_heterogeneous_tool_map_dispatch/call_any_heterogeneous_tool_map_dispatch.baml",
                    "reflect_call_any_phase1/call_any_inferred_and_explicit_class_returns_match/call_any_inferred_and_explicit_class_returns_match.baml",
                    "reflect_call_any_phase1/call_any_inferred_and_explicit_list_returns_match/call_any_inferred_and_explicit_list_returns_match.baml",
                    "reflect_call_any_phase1/call_any_inferred_and_explicit_map_returns_match/call_any_inferred_and_explicit_map_returns_match.baml",
                    "reflect_call_any_phase1/call_any_inferred_and_explicit_throws_match/call_any_inferred_and_explicit_throws_match.baml",
                    "reflect_call_any_phase1/call_any_infers_pins_from_function_value/call_any_infers_pins_from_function_value.baml",
                    "reflect_call_any_phase1/call_any_invalid_argument_error_carries_types/call_any_invalid_argument_error_carries_types.baml",
                    "reflect_call_any_phase1/call_any_lambda_callee/call_any_lambda_callee.baml",
                    "reflect_call_any_phase1/call_any_propagates_callee_typed_throw/call_any_propagates_callee_typed_throw.baml",
                    "reflect_call_any_phase1/call_any_rejects_missing_key_and_type_mismatches/call_any_rejects_missing_key_and_type_mismatches.baml",
                    "reflect_call_any_phase1/call_any_still_invokes_a_non_generic_companion/call_any_still_invokes_a_non_generic_companion.baml",
                    "reflect_call_any_phase1/call_any_widens_int_for_float_param/call_any_widens_int_for_float_param.baml",
                    "reflect_call_any_phase1/get_function_refuses_an_unspecialized_generic_companion/get_function_refuses_an_unspecialized_generic_companion.baml",
                    "reflect_call_any_phase1/get_function_refuses_an_unspecialized_generic_through_any_function/get_function_refuses_an_unspecialized_generic_through_any_function.baml",
                    "reflect_call_any_phase1/get_function_still_extracts_a_non_generic_companion/get_function_still_extracts_a_non_generic_companion.baml",
                    "reflect_call_any_phase1/instantiated_generic_function_reflects_precisely_and_dispatches/instantiated_generic_function_reflects_precisely_and_dispatches.baml",
                    "reflect_call_any_phase1/json_rejects_unknown_uint8array_call_any_results/json_rejects_unknown_uint8array_call_any_results.baml",
                    "reflect_call_any_phase1/json_serializes_unknown_call_any_results_by_runtime_value/json_serializes_unknown_call_any_results_by_runtime_value.baml",
                    "reflect_call_any_phase1/pinned_any_function_specializes_a_generic_value/pinned_any_function_specializes_a_generic_value.baml",
                    "reflect_call_any_phase1/pinned_call_any_runs_the_inferred_instantiation/pinned_call_any_runs_the_inferred_instantiation.baml",
                    "reflect_call_any_phase1/signature_bound_method_drops_receiver/signature_bound_method_drops_receiver.baml",
                    "reflect_call_any_phase1/signature_object_literal_construction/signature_object_literal_construction.baml",
                    "reflect_call_any_phase1/signature_reports_types_and_param_split/signature_reports_types_and_param_split.baml",
                    "spec_support/spec_support.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_class_type_args_at_runtime:
                root = "baml_src",
                suite = "class_type_args_at_runtime",
                files = ["class_type_args_at_runtime/class_type_args_at_runtime.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_generic_match_rigid:
                root = "baml_src",
                suite = "generic_match_rigid",
                files = ["generic_match_rigid/generic_match_rigid.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_generic_match_subtype:
                root = "baml_src",
                suite = "generic_match_subtype",
                files = ["generic_match_subtype/generic_match_subtype.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_generic_match_typevar:
                root = "baml_src",
                suite = "generic_match_typevar",
                files = ["generic_match_typevar/generic_match_typevar.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_catch_clauses:
                root = "baml_src",
                suite = "catch_clauses",
                files = ["catch_clauses/catch_clauses.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_class_spread_runtime:
                root = "baml_src",
                suite = "class_spread_runtime",
                files = ["class_spread_runtime/class_spread_runtime.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_default_method_values:
                root = "baml_src",
                suite = "default_method_values",
                files = ["default_method_values/default_method_values.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_for_loops:
                root = "baml_src",
                suite = "for_loops",
                files = ["for_loops/for_loops.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_null_handling:
                root = "baml_src",
                suite = "null_handling",
                files = ["null_handling/null_handling.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_recorded_member_resolution:
                root = "baml_src",
                suite = "recorded_member_resolution",
                files = ["interfaces/recorded_member_resolution.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_patterns_new_runtime:
                root = "baml_src",
                suite = "patterns_new_runtime",
                files = ["patterns_new_runtime/patterns_new_runtime.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_literal_pattern_membership:
                root = "baml_src",
                suite = "literal_pattern_membership",
                files = ["literal_pattern_membership/literal_pattern_membership.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_match_container_types:
                root = "baml_src",
                suite = "match_container_types",
                files = ["match_container_types/match_container_types.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_match_enum_types:
                root = "baml_src",
                suite = "match_enum_types",
                files = ["match_enum_types/match_enum_types.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_match_types:
                root = "baml_src",
                suite = "match_types",
                files = ["match_types/match_types.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_match_union_typevar:
                root = "baml_src",
                suite = "match_union_typevar",
                files = ["match_union_typevar/match_union_typevar.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_recursive_alias_membership:
                root = "baml_src",
                suite = "recursive_alias_membership",
                files = ["recursive_alias_membership/recursive_alias_membership.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_scoped_type_bindings:
                root = "baml_src",
                suite = "scoped_type_bindings",
                files = [
                    "scoped_type_bindings/unreflect_call/unreflect_call.baml",
                    "scoped_type_bindings/unreflect_word/unreflect_word.baml",
                    "scoped_type_bindings/scoped_type_bindings.baml",
                    "spec_support/spec_support.baml",
                ],
                excludes = ["*an agent spec takes a scoped runtime type*"],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_type_value_narrowing:
                root = "baml_src",
                suite = "type_value_narrowing",
                files = ["type_value_narrowing/type_value_narrowing.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_unit_type:
                root = "baml_src",
                suite = "unit_type",
                files = ["unit_type/unit_type.baml"],
                excludes = [
                    "*a compiled package's tests are members of their declared type*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_function_union_members:
                root = "baml_src",
                suite = "function_union_members",
                files = ["function_union_members/function_union_members.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_future_types:
                root = "baml_src",
                suite = "future_types",
                files = ["future_types/future_types.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_interfaces_associated_types:
                root = "baml_src",
                suite = "interfaces_associated_types",
                files = ["interfaces_associated_types/interfaces_associated_types.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_interfaces_class_generics:
                root = "baml_src",
                suite = "interfaces_class_generics",
                files = ["interfaces_class_generics/interfaces_class_generics.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_bound_method_assignment:
                root = "baml_src",
                suite = "bound_method_assignment",
                files = ["bound_method_assignment/main.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_optional_chain_interface_assignment:
                root = "baml_src",
                suite = "optional_chain_interface_assignment",
                files = [
                    "optional_chain_interface_assignment/optional_chain_interface_assignment.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_generic_function_values:
                root = "baml_src",
                suite = "generic_function_values",
                files = ["generic_function_values/generic_function_values.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_let_type_bounds:
                root = "baml_src",
                suite = "let_type_bounds",
                files = ["let_type_bounds/let_type_bounds.baml"],
                excludes = [
                    "a runtime class extracts through a bounded generic function",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_kind_views_as_types:
                root = "baml_src",
                suite = "kind_views_as_types",
                files = [
                    "kind_views_as_types/implements_any_type.baml",
                    "kind_views_as_types/kind_views_as_types.baml",
                    "kind_views_as_types/user_type_views.baml",
                ],
                excludes = [
                    "a class kind and an array of it are field types",
                    "a builder field and a pending union take kinds",
                    "class and enum kinds are named like their type",
                    "a class field takes a user view",
                    "extends takes a user view for a field",
                    "a builder field and a pending union take user views",
                    "with_types mounts a user view",
                    "a user view of int behaves like reflect.Type.of<int>()",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_alias_bounds:
                root = "baml_src",
                suite = "alias_bounds",
                files = ["alias_bounds/alias_bounds.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_intersection_bounds:
                root = "baml_src",
                suite = "intersection_bounds",
                files = ["intersection_bounds/intersection_bounds.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_inferred_generic_type_args:
                root = "baml_src",
                suite = "inferred_generic_type_args",
                files = ["inferred_generic_type_args/inferred_generic_type_args.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_typesys_optional_chain_type_args:
                root = "baml_src",
                suite = "optional_chain_type_args",
                files = ["optional_chain_type_args/optional_chain_type_args.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_hash_runtime:
                root = "baml_src",
                suite = "hash_runtime",
                files = ["hash_runtime/hashing.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_map_hash:
                root = "baml_src",
                suite = "map_hash",
                files = ["map_hash/map_hash.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_crypto:
                root = "baml_src",
                suite = "crypto",
                files = [
                    "crypto/sha2.baml",
                    "crypto/hmac.baml",
                    "crypto/rsa.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_aws_auth:
                root = "baml_src",
                suite = "aws_auth",
                files = ["aws_auth/aws_auth.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_gcp_auth:
                root = "baml_src",
                suite = "gcp_auth",
                files = ["gcp_auth/gcp_auth.baml"],
                excludes = [],
                cranelift_excludes = [],
                // Loopback tests bind `baml.http.Server`, which is unavailable on WASM.
                wasm_excludes = ["*loopback*"],
                cranelift_envs = [];

            e2e_baml_suite_values_and_dispatch:
                root = "baml_src",
                suite = "values_and_dispatch",
                files = [
                    "floats/floats.baml",
                    "ints/ints.baml",
                    "bigints/bigints.baml",
                    "arrays/sort_compare.baml",
                    "comparable_sort/comparable_sort.baml",
                    "tuples/ordering.baml",
                    "hash/hasher.baml",
                    "unknown_error/unknown_error.baml",
                    "dispatch_binary_ops/dispatch_binary_ops.baml",
                    "generic_interface_methods/virtual_calls_with_type_args.baml",
                    "enum_variant_patterns/enum_variant_or_pattern_guard.baml",
                    "class_keyed_maps/class_keyed_map_growth.baml",
                    "truthiness_unknown/truthiness_of_unknown.baml",
                    "recursive_alias_json/decode_recursive_alias.baml",
                    "universal_map_keys/universal_map_keys.baml",
                    "structural_container_ops/structural_container_ops.baml",
                    "string_array_element_types/string_array_element_types.baml",
                    "impl_matching/function_type_parameter_spelling.baml",
                    "impl_matching/union_optional_template.baml",
                    "impl_matching/nested_unions.baml",
                    "impl_matching/recursive_alias_equality.baml",
                    "indirect_calls/indirect_call_optional_and_kwargs.baml",
                    "indirect_calls/indirect_call_many_type_args.baml",
                ],
                excludes = [
                    // Intentional native divergence: a cycle through a tuple renders as `<...>`,
                    // where the VM renders `…` (covered by `native_baml_src/to_string_interface/cyclic_render/`).
                    "*string_rendering_terminates_on_cycles_through_tuples*",
                    "*override_rendering_terminates_on_cycles_through_tuples*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [
                    // Holds two 32 MiB bigints; the default wasm heap limit is 64 MiB.
                    "*test_bigint_add_and_sub_at_the_cap*",
                ],
                cranelift_envs = [];

            e2e_baml_suite_virtual_call_layout:
                root = "baml_src",
                suite = "virtual_call_layout",
                files = ["virtual_call_layout/virtual_call_layout.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflection:
                root = "baml_src",
                suite = "reflection",
                files = [
                    "anyclass_reflection_phase1/anyclass_fields_and_metadata/anyclass_fields_and_metadata.baml",
                    "bound_method_assignment/specialized_bound_methods/specialized_bound_methods.baml",
                    "drop/generic_hooks_type_args/generic_hooks_type_args.baml",
                    "from_json_interface/nested_generic_envelope/nested_generic_envelope.baml",
                    "item_projections/projection_keeps_interface_args/projection_keeps_interface_args.baml",
                    "map_hash/suspending_hooks/suspending_hooks.baml",
                    "reflect_call_any_phase1/function_kinds_and_call_any/function_kinds_and_call_any.baml",
                    "reflect_instantiate/instantiate_enum_tuple_and_to_baml/instantiate_enum_tuple_and_to_baml.baml",
                    "reflect_instantiate/kind_views_and_instantiate/kind_views_and_instantiate.baml",
                    "reflect_lookups/package_lookups_and_async_call_any/package_lookups_and_async_call_any.baml",
                    "reflect_type_of/equality_and_of_value/equality_and_of_value.baml",
                    "reflect_type_of_generic/type_args_through_values_and_dispatch/type_args_through_values_and_dispatch.baml",
                    "scoped_type_bindings/bound_method_let_type/bound_method_let_type.baml",
                    "type_kinds/adversarial_edge_cases/adversarial_edge_cases.baml",
                    "type_kinds/forged_receivers/forged_receivers.baml",
                    "type_kinds/implements_and_renderable/implements_and_renderable.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_core_language:
                root = "baml_src",
                suite = "core_language",
                files = [
                    "functions/functions.baml",
                    "functions/fib_and_mixed_arithmetic.baml",
                    "operators/operators.baml",
                    "floats/float_remainder_edges.baml",
                    "truthiness/truthiness.baml",
                    "truthiness/union_condition_values.baml",
                    "classes/classes.baml",
                    "arrays/arrays.baml",
                    "maps/maps.baml",
                    "clone/clone.baml",
                    "is_operator/is_operator.baml",
                    "closures/closures.baml",
                    "closures/cells.baml",
                    "lambdas/lambdas.baml",
                    "iter/iter.baml",
                    "iter/array_callbacks_on_ints.baml",
                    "strings/length_and_array_at_values.baml",
                    "interfaces/virtual_field_offsets.baml",
                    "defer_blocks/defer.baml",
                    "defer_blocks/multi_frame_throw_unwind.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_concurrency:
                root = "baml_src",
                suite = "concurrency",
                files = [
                    "sync/sync.baml",
                    "sync/semaphore_opposite_order.baml",
                    "future_methods/future_methods.baml",
                    "future_all_settled/future_all_settled.baml",
                    "future_combinators/all_collects_in_order/all_collects_in_order.baml",
                    "future_combinators/all_rethrows_failure_to_catch/all_rethrows_failure_to_catch.baml",
                    "future_combinators/all_rethrows_first_input_failure_not_first_settled/all_rethrows_first_input_failure_not_first_settled.baml",
                    "future_combinators/all_settled_collects_in_order/all_settled_collects_in_order.baml",
                    "future_combinators/any_all_fail_errors_in_input_order/any_all_fail_errors_in_input_order.baml",
                    "future_combinators/any_all_fail_throws_allfailed/any_all_fail_throws_allfailed.baml",
                    "future_combinators/any_all_success_returns_a_value/any_all_success_returns_a_value.baml",
                    "future_combinators/any_returns_first_success/any_returns_first_success.baml",
                    "future_combinators/await_catch_binds_to_await_not_future/await_catch_binds_to_await_not_future.baml",
                    "future_combinators/await_inside_direct_closure/await_inside_direct_closure.baml",
                    "future_combinators/await_inside_map_lambda/await_inside_map_lambda.baml",
                    "future_combinators/race_returns_first_to_settle/race_returns_first_to_settle.baml",
                    "with_timeout/with_timeout.baml",
                    "with_timeout/timeout_type.baml",
                    "cancel_token/cancel_token.baml",
                    "cancel_token/cancel_return_count.baml",
                    "cancel_unwind/cancel_unwind.baml",
                    "spawn_throws/spawn_throws.baml",
                    "spawn_plan/spawn_plan.baml",
                    "spawn_panics/spawn_panics.baml",
                    "spawn_basic/par_sum_work_stealing.baml",
                    "panic_channel/user_panic_classes.baml",
                    "drop/drop.baml",
                    "drop/drop_shared_counter.baml",
                    "gc/stw_safepoint_tight_loop.baml",
                ],
                excludes = [
                    "*reflection refuses a run-time baml.panics.Panic witness*",
                    "*reflection refuses a run-time witness for a user in_class_only interface*",
                    "*reflection refuses a dynamic class for an interface requiring baml.panics.Panic*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_WORKERS", "4")];

            e2e_baml_suite_task_report:
                root = "baml_src",
                suite = "task_report",
                files = ["task_report/task_report.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_WORKERS", "4")];

            e2e_baml_suite_scope:
                root = "baml_src",
                suite = "scope",
                files = ["scope/scope.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_WORKERS", "4")];

            e2e_baml_suite_native_only:
                root = "native_baml_src",
                suite = "native_only",
                files = [
                    "impl_matching/blanket_impl_on_tuples_and_functions.baml",
                    "impl_matching/generic_function_type_impl.baml",
                    "impl_matching/large_union_without_a_match.baml",
                    "impl_matching/union_binding_across_members.baml",
                    "interfaces/requires_transitive/requires_transitive.baml",
                    "interfaces/requires_visits_each_once/requires_visits_each_once.baml",
                    "reflect_forged_package/reflect_forged_package.baml",
                    "to_string_default/byte_array_rendering.baml",
                    "to_string_interface/cyclic_render/cyclic_render.baml",
                    "type_kinds/any_function_implements/any_function_implements.baml",
                    "type_kinds/to_baml_rendering/to_baml_rendering.baml",
                    "url/url_collections_json_and_io.baml",
                    "url/url_parsing_and_codecs.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                // `std_url` intentionally returns `ErrorKind::Unsupported` for
                // `from_file_path` / `to_file_path` on `wasm32-unknown-unknown`.
                wasm_excludes = [
                    "*file_paths_round_trip*",
                    "*file_path_errors_report_their_kind*",
                ],
                cranelift_envs = [];

            e2e_baml_suite_ns_sync_channel:
                root = "native_baml_src",
                suite = "sync_channel",
                files = ["sync/channel.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_ns_spawn:
                root = "native_baml_src",
                suite = "spawn",
                files = ["spawn/task_id.baml", "spawn/os_thread.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [
                    "spawn with OsThread preserves thread affinity across sleep and does not inherit into child spawn",
                    "spawn with two OsThreads overrides to the last OsThread",
                    "OsThread equality and map keys reflect underlying thread identity",
                ],
                cranelift_envs = [];

            e2e_baml_suite_ns_rust_functions:
                root = "native_baml_src",
                suite = "rust_functions",
                files = ["rust_functions/values.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_compiled_package_identity:
                root = "baml_src",
                suite = "compiled_package_identity",
                files = ["compiled_package_identity/compiled_package_identity.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_mount_transitive_identity:
                root = "baml_src",
                suite = "mount_transitive_identity",
                files = ["mount_transitive_identity/mount_transitive_identity.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_mounted_package_calls:
                root = "baml_src",
                suite = "mounted_package_calls",
                files = ["mounted_package_calls/mounted_package_calls.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_mounted_package_patterns:
                root = "baml_src",
                suite = "mounted_package_patterns",
                files = ["mounted_package_patterns/mounted_package_patterns.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_runtime_package_compile_phase1:
                root = "baml_src",
                suite = "runtime_package_compile_phase1",
                files = [
                    "runtime_package_compile_phase1/current_package.baml",
                    "runtime_package_compile_phase1/finish_pins.baml",
                    "runtime_package_compile_phase1/mounts_implementing_a_third_packages_interface/mounts_implementing_a_third_packages_interface.baml",
                    "runtime_package_compile_phase1/runtime_package_compile_phase1.baml",
                    "spec_support/spec_support.baml",
                ],
                excludes = [
                    "*finish refuses the base of the view*",
                    "*mounted runtime types do not leak into phantom stub diagnostics*",
                ],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_type_checker:
                root = "baml_src",
                suite = "type_checker",
                files = [
                    "compiler/assertions.baml",
                    "compiler/generics/alias_cycles.baml",
                    "clone/compiler_checks.baml",
                    "compiler/match_reachability/match_reachability.baml",
                    "global_variables/syntax_calls/syntax_calls.baml",
                    "impl_matching/type_heads.baml",
                    "interface_associated_diagnostics/interface_associated_diagnostics.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_dynamic_package_deps:
                root = "native_baml_src",
                suite = "dynamic_package_deps",
                files = ["dynamic_package_deps/dynamic_package_deps.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_package_diagnostics:
                root = "native_baml_src",
                suite = "reflect_package_diagnostics",
                files = ["reflect_package_diagnostics/reflect_package_diagnostics.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_reflect_introspection:
                root = "native_baml_src",
                suite = "reflect_introspection",
                files = ["reflect_introspection/reflect_introspection.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_typed_tags:
                root = "native_baml_src",
                suite = "typed_tags",
                files = ["typed_tags/typed_tags.baml", "typed_tags/function_tags.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_default_impls:
                root = "native_baml_src",
                suite = "default_impls",
                files = ["default_impls/default_impls.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_inline_functions:
                root = "native_baml_src",
                suite = "inline_functions",
                files = ["inline_functions/inline_functions.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            // ================================================================
            // `ai.Prompt` Assembly, Accessors, and Tagged Templates
            // ================================================================
            // Note: `promptast_accessors/promptast_accessors.baml` and
            // `prompt_tag_runtime/prompt_tag_runtime.baml` still construct
            // `ai.Context` via `ai.internal.build_output_format(...)`, which
            // remains unimplemented on native/wasm until `ai.OutputFormat` is
            // ported. `ai_prompt_assemble` mirrors all prompt-assembly and
            // accessor coverage without calling `build_output_format`.

            e2e_baml_suite_ai_prompt_assemble:
                root = "baml_src",
                suite = "ai_prompt_assemble",
                files = ["ai_prompt_assemble/ai_prompt_assemble.baml"],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            e2e_baml_suite_tagged_template_runtime:
                root = "baml_src",
                suite = "tagged_template_runtime",
                files = [
                    "tagged_template_runtime/tagged_template_runtime.baml",
                    "prompt_parameter/prompt_parameter.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];

            // ================================================================
            // Ownership, Borrow Checker & Deterministic Drops (BEP-110)
            // ================================================================

            e2e_baml_suite_ownership_binding_lifetime:
                root = "baml_src",
                suite = "ownership_binding_lifetime",
                files = [
                    "ownership/binding_lifetime/boundaries/boundaries.baml",
                    "ownership/binding_lifetime/doc_snippets/doc_snippets.baml",
                    "ownership/binding_lifetime/folding/folding.baml",
                    "ownership/binding_lifetime/nll_chains_loops/nll_chains_loops.baml",
                    "ownership/binding_lifetime/non_interference/non_interference.baml",
                    "ownership/binding_lifetime/permissions/permissions.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_VERIFY_DROPS", "1")];

            e2e_baml_suite_ownership_core_and_drops:
                root = "baml_src",
                suite = "ownership_core_and_drops",
                files = [
                    "ownership/core_and_borrows/bep110_alignment_gaps/bep110_alignment_gaps.baml",
                    "ownership/core_and_borrows/exclusive_drop_wrappers_and_is_owned/exclusive_drop_wrappers_and_is_owned.baml",
                    "ownership/core_and_borrows/generics_unknown_interfaces_unions_boundary/generics_unknown_interfaces_unions_boundary.baml",
                    "ownership/core_and_borrows/implements_clone_auto_derive/implements_clone_auto_derive.baml",
                    "ownership/core_and_borrows/interface_dispatch_mut_args_static_and_reflect/interface_dispatch_mut_args_static_and_reflect.baml",
                    "ownership/core_and_borrows/lends_get_or_make_slot_ref_and_chains/lends_get_or_make_slot_ref_and_chains.baml",
                    "ownership/core_and_borrows/nll_control_flow_short_circuit_loops_and_unwind/nll_control_flow_short_circuit_loops_and_unwind.baml",
                    "ownership/core_and_borrows/own_borrow_mut_place_alias_and_slot_ref/own_borrow_mut_place_alias_and_slot_ref.baml",
                    "ownership/core_and_borrows/take_all_containers/take_all_containers.baml",
                    "ownership/drops_and_lends/closure_drop_and_once_consumption/closure_drop_and_once_consumption.baml",
                    "ownership/drops_and_lends/conditional_move_drop_flags/conditional_move_drop_flags.baml",
                    "ownership/drops_and_lends/defer_throw_cause_and_lend_cleanup_catch/defer_throw_cause_and_lend_cleanup_catch.baml",
                    "ownership/drops_and_lends/deterministic_drop/deterministic_drop.baml",
                    "ownership/drops_and_lends/implicit_move_into_aggregates_no_premature_drop/implicit_move_into_aggregates_no_premature_drop.baml",
                    "ownership/drops_and_lends/lend_and_cleanup_after_loan/lend_and_cleanup_after_loan.baml",
                    "ownership/drops_and_lends/match_if_let_while_let_arm_drop_flags/match_if_let_while_let_arm_drop_flags.baml",
                    "ownership/drops_and_lends/opaque_generic_unknown_interface_deterministic_drop/opaque_generic_unknown_interface_deterministic_drop.baml",
                    "ownership/drops_and_lends/pure_lend_disjoint_defer/pure_lend_disjoint_defer.baml",
                    "ownership/drops_and_lends/randomized_property_drop_sanitizer/randomized_property_drop_sanitizer.baml",
                    "ownership/drops_and_lends/recursive_class_deterministic_drop_order/recursive_class_deterministic_drop_order.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_VERIFY_DROPS", "1")];

            e2e_baml_suite_ownership_concurrency_and_reflection:
                root = "baml_src",
                suite = "ownership_concurrency_and_reflection",
                files = [
                    "ownership/concurrency/channel_scope_and_global_spawn/channel_scope_and_global_spawn.baml",
                    "ownership/concurrency/disjoint_borrows_and_tasks/disjoint_borrows_and_tasks.baml",
                    "ownership/concurrency/global_and_global_spawn/global_and_global_spawn.baml",
                    "ownership/concurrency/mutex_and_semaphore_with_generics_unknown_drop_and_unwind/mutex_and_semaphore_with_generics_unknown_drop_and_unwind.baml",
                    "ownership/concurrency/mutex_reentrancy_and_deadlock/mutex_reentrancy_and_deadlock.baml",
                    "ownership/concurrency/mutex_scope_spawn_open_cart_tracked/mutex_scope_spawn_open_cart_tracked.baml",
                    "ownership/reflection_and_dynamic/any_function_dynamic_calls/any_function_dynamic_calls.baml",
                    "ownership/reflection_and_dynamic/dynamic_call_errors_and_coercion/dynamic_call_errors_and_coercion.baml",
                    "ownership/reflection_and_dynamic/mounted_package_is_mut_and_auto_clone/mounted_package_is_mut_and_auto_clone.baml",
                    "ownership/reflection_and_dynamic/reflection_lends/reflection_lends.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_VERIFY_DROPS", "1")];

            e2e_baml_suite_ownership_audits_and_adversarial:
                root = "baml_src",
                suite = "ownership_audits_and_adversarial",
                files = [
                    "ownership/audits/borrow_mut_invariance/borrow_mut_invariance.baml",
                    "ownership/audits/branching_views_coalesce_if_match/branching_views_coalesce_if_match.baml",
                    "ownership/audits/channel_send_drop_semantics/channel_send_drop_semantics.baml",
                    "ownership/audits/containers_iteration_filled_clear/containers_iteration_filled_clear.baml",
                    "ownership/audits/deadlock_bg_timer_sender_drop_generic_clone_and_is_owned/deadlock_bg_timer_sender_drop_generic_clone_and_is_owned.baml",
                    "ownership/audits/dynamic_calls_marks_unused_args_and_throws/dynamic_calls_marks_unused_args_and_throws.baml",
                    "ownership/audits/projected_unnamed_lends_temp/projected_unnamed_lends_temp.baml",
                    "ownership/audits/reflection_borrowed_and_lends/reflection_borrowed_and_lends.baml",
                    "ownership/audits/spread_overwrite_and_own_destructuring_drops/spread_overwrite_and_own_destructuring_drops.baml",
                    "ownership/audits/structural_borrow_view_elems_and_short_circuit_nll/structural_borrow_view_elems_and_short_circuit_nll.baml",
                    "ownership/adversarial/array_iterator_partial_consume_take_and_gc/array_iterator_partial_consume_take_and_gc.baml",
                    "ownership/adversarial/chained_unnamed_lends_arg/chained_unnamed_lends_arg.baml",
                    "ownership/adversarial/enum_and_tuple_clone/enum_and_tuple_clone.baml",
                    "ownership/adversarial/for_own_array_early_break/for_own_array_early_break.baml",
                    "ownership/adversarial/for_own_map_and_early_break/for_own_map_and_early_break.baml",
                    "ownership/adversarial/if_borrow_view_scrutinee_borrows_t2/if_borrow_view_scrutinee_borrows_t2.baml",
                    "ownership/adversarial/map_delete_and_set_remove_drop_keys/map_delete_and_set_remove_drop_keys.baml",
                    "ownership/adversarial/map_iterators_clone_gate_and_no_uaf/map_iterators_clone_gate_and_no_uaf.baml",
                    "ownership/adversarial/map_set_duplicate_drop_key/map_set_duplicate_drop_key.baml",
                    "ownership/adversarial/map_spread_and_index_overwrite_drops/map_spread_and_index_overwrite_drops.baml",
                    "ownership/adversarial/nll_across_try_catch/nll_across_try_catch.baml",
                    "ownership/adversarial/reentrant_lock_and_deadlock_concrete_panics/reentrant_lock_and_deadlock_concrete_panics.baml",
                    "ownership/adversarial/reflect_class_instantiate_error_drops_fields/reflect_class_instantiate_error_drops_fields.baml",
                    "ownership/adversarial/reflect_tuple_instantiate_own_and_error/reflect_tuple_instantiate_own_and_error.baml",
                    "ownership/adversarial/set_of_drop_tickets_for_own/set_of_drop_tickets_for_own.baml",
                    "ownership/adversarial/undrained_channel_drops_buffered_tickets/undrained_channel_drops_buffered_tickets.baml",
                    "ownership/phase_a/bound_methods_virtual_fields_and_once_closures/bound_methods_virtual_fields_and_once_closures.baml",
                    "ownership/phase_a/lends_if_let_match_and_defer_try_catch/lends_if_let_match_and_defer_try_catch.baml",
                    "ownership/phase_a/overwrite_drops_fields_arrays_maps_and_slot_refs/overwrite_drops_fields_arrays_maps_and_slot_refs.baml",
                    "ownership/phase_a/runtime_drop_boundaries_and_stdlib_clones/runtime_drop_boundaries_and_stdlib_clones.baml",
                    "ownership/phase_a/view_array_and_map_preserve_borrowed_flag/view_array_and_map_preserve_borrowed_flag.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [("BAML_VERIFY_DROPS", "1")];

            e2e_baml_suite_compiler_ownership:
                root = "baml_src",
                suite = "compiler_ownership",
                files = [
                    "compiler/assertions.baml",
                    "compiler/ownership/boundaries_advanced/boundaries_advanced.baml",
                    "compiler/ownership/boundaries_core/boundaries_core.baml",
                    "compiler/ownership/doc_and_regressions/doc_and_regressions.baml",
                    "compiler/ownership/e2e_compile_errors/e2e_compile_errors.baml",
                ],
                excludes = [],
                cranelift_excludes = [],
                wasm_excludes = [],
                cranelift_envs = [];
        }
    };
}

pub(crate) use for_each_corpus_suite;
