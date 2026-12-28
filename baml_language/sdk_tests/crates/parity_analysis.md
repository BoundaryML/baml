# SDK test coverage parity

This report inventories checked-in test declarations. It does not report whether tests passed.

Distinct exact test IDs: 766. IDs with complete required parity: 191. Required gaps: 1372.

Baseline ratchet: WORSE. Required gaps: 1372 (baseline: 1375). Present declarations: 1263 (baseline: 1279). Newly missing required pairs: 0. Resolved baseline gaps: 3. Weakened requirements: 0.

## Python-baselined parity

Parity is the share of the 407 test IDs declared in `python_pydantic2` that are also declared in each SDK environment. SDK-only test IDs do not affect these percentages.

| SDK environment | Matching Python test IDs | Parity |
| --- | ---: | ---: |
| python_pydantic2 | 407 / 407 | 100.0% |
| typescript_node | 198 / 407 | 48.6% |
| rust | 250 / 407 | 61.4% |
| go | 42 / 407 | 10.3% |

| Test case | python_pydantic2 | typescript_node | rust | go | Required in | Reason |
| --- | --- | --- | --- | --- | --- | --- |
| docstrings_etc/class_doc_summary_and_attributes | - | - | - | y | all |  |
| docstrings_etc/enum_doc_summary_and_members | - | - | - | y | all |  |
| docstrings_etc/enum_summary_only_omits_member_comments | - | - | - | y | all |  |
| docstrings_etc/go_codegen_function_doc_comment | - | - | - | y | all |  |
| docstrings_etc/go_package_name_names_the_root_package | - | - | - | y | go | Go spells the package name in generated code |
| docstrings_etc/imports | - | - | - | y | all |  |
| docstrings_etc/main_class_doc_summary_and_attributes_section | y | y | y | - | all |  |
| docstrings_etc/main_enum_doc_summary_and_members_section | y | y | y | - | all |  |
| docstrings_etc/main_enum_summary_only_omits_members_section | y | - | y | - | all |  |
| docstrings_etc/main_imports_symbols_reachable | y | y | y | - | all |  |
| docstrings_etc/main_no_inline_field_or_variant_doc_artifacts | y | y | y | - | all |  |
| docstrings_etc/main_undocumented_field_listed_as_bare_name_under_attributes | y | - | y | - | all |  |
| docstrings_etc/no_inline_field_or_variant_doc_artifacts | - | - | - | y | all |  |
| docstrings_etc/undocumented_field_has_no_doc_artifact | - | - | - | y | all |  |
| function_calls/async_callback_can_use_originating_loop_resources_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/async_callback_can_use_originating_loop_resources_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/async_callback_inherits_application_context_across_suspension_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/async_callback_reenters_async_baml_python_only | y | - | - | - | python_pydantic2 | Python loop/ContextVar and Node AsyncLocalStorage assertions |
| function_calls/async_callback_reenters_sync_baml_python_only | y | - | - | - | python_pydantic2 | sync callback re-entry differs between Python and Node |
| function_calls/async_entry_sync_callback_inherits_application_context_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/async_reentry_preserves_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/baml_closure_decodes_multiple_args_and_structured_return_values | y | y | y | y | all | C# covers this canonical behavior in its native integration harness |
| function_calls/baml_closure_is_a_native_callable_with_host_language_arguments | y | y | y | y | all | C# covers this canonical behavior in its native integration harness |
| function_calls/baml_closure_is_reusable_and_retains_mutable_captures | y | y | y | y | all | C# covers this canonical behavior in its native integration harness |
| function_calls/baml_error_carries_baml_trace | - | - | - | y | all |  |
| function_calls/baml_time_class_and_field_wire_names_are_exact | - | - | - | y | all |  |
| function_calls/baml_time_constructors_and_parsers_return_lossless_internal_values | - | - | - | y | all |  |
| function_calls/baml_time_go_constructed_values_round_trip_at_numeric_boundaries | - | - | - | y | all |  |
| function_calls/baml_time_malformed_values_fail_at_the_earliest_typed_boundary | - | - | - | y | all |  |
| function_calls/baml_time_nested_containers_and_baml_field_inspection | - | - | - | y | all |  |
| function_calls/baml_time_nullable_and_defaulted_positions | - | - | - | y | all |  |
| function_calls/baml_time_raw_class_transport_does_not_enforce_semantic_invariants | - | - | - | y | all |  |
| function_calls/baml_trace_is_embedded_in_go_error_string | - | - | - | y | all |  |
| function_calls/boolean_timeout_rejected_python_only | y | - | - | - | all |  |
| function_calls/callable_entry_invokes_callback | y | y | - | - | all |  |
| function_calls/callable_entry_waits_for_callback_completion | y | y | - | - | all |  |
| function_calls/callback_reenters_baml | y | y | - | - | all |  |
| function_calls/callback_reuse_across_event_loop_turns_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/callback_reuse_after_previous_application_loop_is_closed_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/callback_suppresses_task_cancellation_and_returns_late_python_only | y | - | - | - | python_pydantic2 | Python callback suppression of cancellation and late results |
| function_calls/callback_task_cancelled_before_first_execution_completes_call_python_only | y | - | - | - | python_pydantic2 | Python task factory cancellation before callback execution |
| function_calls/callback_throws_caught_and_replaced_makes_the_function_infallible | - | - | y | - | rust | validates Rust-specific inferred callback error unions |
| function_calls/callback_throws_caught_then_rethrown_value_is_the_replacement_union | - | - | y | - | rust | validates Rust-specific inferred callback error unions |
| function_calls/callback_throws_rethrown_carries_the_effect_param_into_the_error_union | - | - | y | - | rust | validates Rust-specific inferred callback error unions |
| function_calls/cancel_controls_with_cancelled_context_go_only | - | - | - | y | go | Go cancellation controls remain usable with a canceled context |
| function_calls/cancellation_async_call_returns_none | y | - | y | - | all |  |
| function_calls/cancellation_async_cancel_skips_later_step | y | - | - | - | python_pydantic2 | drives Python asyncio cancellation (task.cancel / wait_for) |
| function_calls/cancellation_async_cancel_via_asyncio_timeout | y | - | y | - | all |  |
| function_calls/cancellation_async_cancel_via_call_context | y | - | y | - | all |  |
| function_calls/cancellation_async_cancel_via_task_cancel | y | - | y | - | all |  |
| function_calls/cancellation_async_cancel_via_task_group_sibling | y | - | y | - | all |  |
| function_calls/cancellation_can_pre_abort_async_baml_cancellation | - | y | - | - | all |  |
| function_calls/cancellation_cancels_an_async_generated_free_function | - | y | - | - | all |  |
| function_calls/cancellation_cancels_an_async_generated_instance_method | - | y | - | - | all |  |
| function_calls/cancellation_detaches_a_completed_call_before_aborting_the_remaining_call | - | y | - | - | all |  |
| function_calls/cancellation_immediately_cancels_every_call_attached_after_abort | - | y | - | - | all |  |
| function_calls/cancellation_pre_aborts_a_generated_synchronous_call | - | y | - | - | all |  |
| function_calls/cancellation_surfaces_a_reused_call_context_as_abort_error_with_baml_reason | - | y | - | - | all |  |
| function_calls/cancellation_surfaces_async_cancellation_as_abort_error_with_baml_reason | - | y | - | - | all |  |
| function_calls/cancellation_surfaces_cancellation_through_promise_all | - | y | - | - | all |  |
| function_calls/cancellation_surfaces_sync_pre_aborted_cancellation_as_abort_error | - | y | - | - | all |  |
| function_calls/cancellation_sync_call_returns_none | y | - | y | - | all |  |
| function_calls/cancellation_sync_cancel_via_call_context | y | - | y | - | all |  |
| function_calls/cancelled_waiter_does_not_end_host_execution | y | y | - | - | all |  |
| function_calls/cancelled_waiter_keeps_host_context_through_cleanup_python_only | y | - | - | - | python_pydantic2 | Python task unwinding and ContextVar semantics |
| function_calls/cancelled_waiter_keeps_host_resource_until_promise_exit_typescript_only | - | y | - | - | typescript_node | Node AsyncResource destruction and AsyncLocalStorage |
| function_calls/cancelled_waiter_stays_cancelled_when_callback_returns_late | y | y | - | - | all |  |
| function_calls/cancelling_call_delivers_cancellation_and_allows_callback_cleanup_python_only | y | - | - | - | python_pydantic2 | Python callback task and event loop ownership |
| function_calls/canonical_json_class_union_uses_declared_field_codecs | - | - | - | y | all |  |
| function_calls/canonical_json_composes_through_containers_and_classes | - | - | y | y | all |  |
| function_calls/canonical_json_defaults_and_callbacks | - | - | y | y | all |  |
| function_calls/canonical_json_dynamic_union | - | - | - | y | all |  |
| function_calls/canonical_json_rejects_extensions_before_dispatch | - | - | - | y | all |  |
| function_calls/canonical_json_round_trips_at_top_level_and_through_alias | - | - | y | y | all |  |
| function_calls/clean_exit_helper_process | - | - | - | y | all |  |
| function_calls/clean_exit_terminates_process_with_code | - | - | - | y | all |  |
| function_calls/closure_call_async_can_be_reused_after_creation_loop_closes_python_only | y | - | - | - | python_pydantic2 | Python returned closure reuse across application loops |
| function_calls/closure_call_async_cancels_its_retained_callback_python_only | y | - | - | - | python_pydantic2 | Python closure async entry cancellation delivery |
| function_calls/closure_call_async_preserves_binding_and_exception_identity_python_only | y | - | - | - | python_pydantic2 | Python closure async entry argument and error semantics |
| function_calls/closure_call_async_uses_invoking_loop_and_context_python_only | y | - | - | - | python_pydantic2 | Python explicit async closure entry and context capture |
| function_calls/completed_call_can_reuse_callback | y | y | - | - | all |  |
| function_calls/completed_call_does_not_pin_reused_callback_to_old_context_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/composite_token_observes_every_source | y | y | y | - | all |  |
| function_calls/concurrent_calls_isolate_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/concurrent_calls_keep_callback_results_independent | y | y | - | - | all |  |
| function_calls/concurrent_calls_share_callback_without_sharing_context_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/cooperative_abort_allows_callback_cleanup_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/cooperative_abort_cleans_up_retained_callback_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/empty_class_self_round_trip | - | - | - | y | all |  |
| function_calls/empty_controls | y | y | y | - | all |  |
| function_calls/error_call_cancellation_preserves_context_identity | - | - | - | y | all |  |
| function_calls/error_string_is_non_empty | - | - | - | y | all |  |
| function_calls/errors_baml_error_carries_baml_trace | y | - | y | - | all |  |
| function_calls/errors_baml_trace_spliced_into_python_traceback | y | - | y | - | all |  |
| function_calls/errors_cancellation_surfaces_as_baml_panic | y | - | y | - | all |  |
| function_calls/errors_clean_exit_terminates_process_with_code | - | - | y | - | all |  |
| function_calls/errors_clean_exit_terminates_process_with_code_0 | y | - | - | - | all |  |
| function_calls/errors_clean_exit_terminates_process_with_code_7 | y | - | - | - | all |  |
| function_calls/errors_host_invalid_argument_wraps_baml_errors_invalid_argument | y | - | y | - | all |  |
| function_calls/errors_stdlib_error_surfaces_as_baml_error | y | - | y | - | all |  |
| function_calls/errors_str_is_non_empty | y | - | y | - | all |  |
| function_calls/errors_union_throws_preserves_class_name | y | y | y | - | all |  |
| function_calls/errors_user_panic_surfaces_as_baml_panic | y | - | y | - | all |  |
| function_calls/errors_user_throw_surfaces_declared_instance | y | - | y | - | all |  |
| function_calls/four_call_forms | y | y | y | - | all |  |
| function_calls/four_call_forms_async | y | y | y | - | all |  |
| function_calls/generic_calls_choose_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_consume_int_wrapper_baseline | y | - | y | - | all |  |
| function_calls/generic_calls_extract_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_generic_free_fn_requires_binding | y | - | y | - | all |  |
| function_calls/generic_calls_generic_static_infers_binding | y | - | y | - | all |  |
| function_calls/generic_calls_genericbox_get_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_genericbox_new_static_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_genericbox_pair_with_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_genericbox_static_class_type_param | y | y | - | - | python_pydantic2, typescript_node | the class-TypeVar static is covered by Go's Test_generic methods test and by Python and TypeScript here (review/gap-ledger) |
| function_calls/generic_calls_identity_async_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_identity_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_instance_method_unparameterized_receiver_raises | y | - | y | - | all |  |
| function_calls/generic_calls_list_head_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_make_int_box_reified | y | - | y | - | all |  |
| function_calls/generic_calls_make_int_container_reified | y | - | y | - | all |  |
| function_calls/generic_calls_make_int_str_bool_triple_reified | y | - | y | - | all |  |
| function_calls/generic_calls_make_nested_box_reified | y | - | y | - | all |  |
| function_calls/generic_calls_make_triple_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_named_static_distinct_typevar_names | y | - | y | - | all |  |
| function_calls/generic_calls_one_type_arg_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_parse_as_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_read_items_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_second_of_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_subscript_wrong_arity_raises | y | - | y | - | all |  |
| function_calls/generic_calls_tag_or_value_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_two_type_args_explicit | y | - | y | - | all |  |
| function_calls/generic_calls_wrap_explicit | y | - | y | - | all |  |
| function_calls/generic_class_instantiated_at_int | - | - | - | y | all |  |
| function_calls/generic_class_with_a_json_field_round_trips | - | - | - | y | all |  |
| function_calls/generic_classes_containers_and_concrete_outputs | - | - | - | y | all |  |
| function_calls/generic_defaulted_parameters_use_option_setters | - | - | - | y | go | pins Go's functional-option setters, generic when the defaulted value mentions a type parameter |
| function_calls/generic_host_callbacks_share_the_function_type_parameters | - | - | - | y | go | pins Go's generic host-callback adapters |
| function_calls/generic_identity_accepts_nested_dynamic_containers | - | - | - | y | all |  |
| function_calls/generic_identity_inference_and_explicit_types | - | - | - | y | all |  |
| function_calls/generic_inference_apply_closure_poisons_typevars_must_specify | y | - | - | - | all |  |
| function_calls/generic_inference_apply_closure_typevars_specified_succeeds | y | y | - | - | python_pydantic2, typescript_node | Python's test_generic_inference_apply_closure_typevars_specified_succeeds is the same case (review/gap-ledger) |
| function_calls/generic_inference_body_only_var_still_requires_binding | y | - | - | - | all |  |
| function_calls/generic_inference_choose_divergent_generic_instances_union | y | - | - | - | all |  |
| function_calls/generic_inference_choose_infers_divergent_union | y | - | - | - | all |  |
| function_calls/generic_inference_choose_infers_unified_typevar | y | - | - | - | all |  |
| function_calls/generic_inference_choose_union_outside_container_is_sound | y | - | - | - | all |  |
| function_calls/generic_inference_combine_invariant_class_arg_conflict_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_default_only_value_position | y | - | - | - | python_pydantic2 | validates Python default-argument stubs and runtime TypeVar inference |
| function_calls/generic_inference_elem_type_heterogeneous_array_unifies | y | - | - | - | all |  |
| function_calls/generic_inference_elem_type_homogeneous_array_is_single_type | y | - | - | - | all |  |
| function_calls/generic_inference_elem_type_three_way_heterogeneous_array_unifies | y | - | - | - | all |  |
| function_calls/generic_inference_extract_fully_unbound_nested_pair_recovers_all_vars | y | - | - | - | all |  |
| function_calls/generic_inference_extract_infers_four_typevars_from_nesting | y | - | - | - | all |  |
| function_calls/generic_inference_first_or_empty_list_requires_binding | y | - | - | - | python_pydantic2 | a dynamic host has no static element type for an empty container; the typed SDKs state theirs and round-trip |
| function_calls/generic_inference_first_or_nonempty_infers_element | y | - | - | - | all |  |
| function_calls/generic_inference_generic_static_infers_own_typevar | y | - | - | - | all |  |
| function_calls/generic_inference_genericbox_get_infers_class_var_from_receiver | y | - | - | - | all |  |
| function_calls/generic_inference_genericbox_pair_with_infers_method_typevar | y | - | - | - | all |  |
| function_calls/generic_inference_genericbox_pair_with_unbound_receiver_recovers_class_var | y | - | - | - | all |  |
| function_calls/generic_inference_glue_invariant_and_covariant_agree_binds | y | - | - | - | all |  |
| function_calls/generic_inference_glue_invariant_vs_covariant_conflict_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_host_only_object_not_encodable_from_python | y | - | - | - | all |  |
| function_calls/generic_inference_identity_async_infers | y | - | - | - | all |  |
| function_calls/generic_inference_identity_enum_round_trips | y | - | - | - | all |  |
| function_calls/generic_inference_identity_infers_generic_instance | y | - | - | - | all |  |
| function_calls/generic_inference_identity_infers_primitives | y | - | - | - | all |  |
| function_calls/generic_inference_identity_infers_user_class | y | - | - | - | all |  |
| function_calls/generic_inference_identity_nested_unbound_round_trips | y | - | - | - | all |  |
| function_calls/generic_inference_identity_null_binds_null | y | - | - | - | all |  |
| function_calls/generic_inference_identity_unbound_generic_instance_round_trips | y | - | - | - | all |  |
| function_calls/generic_inference_list_head_infers_from_recursive_generic | y | - | - | - | all |  |
| function_calls/generic_inference_list_head_unbound_recursive_recovers_t_from_fields | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_full_subscript_contradicted_by_actual_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_heterogeneous_list_element_unions | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_infers_multiple_typevars | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_partial_explicit_then_infer | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_partial_subscript_requires_full_arity | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_subscript_fully_bound | y | - | - | - | all |  |
| function_calls/generic_inference_make_triple_types_kwarg_contradicted_by_actual_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_maybe_id_null_round_trips | y | - | - | - | all |  |
| function_calls/generic_inference_maybe_id_present_value_infers | y | - | - | - | all |  |
| function_calls/generic_inference_merge_invariant_map_value_conflict_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_named_static_infers_distinct_typevars | y | - | - | - | all |  |
| function_calls/generic_inference_one_type_arg_explicit_types_succeeds | y | - | - | - | all |  |
| function_calls/generic_inference_pair_invariant_list_agree_binds | y | - | - | - | all |  |
| function_calls/generic_inference_pair_invariant_list_conflict_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_parse_as_explicit_types_succeeds | y | - | - | - | all |  |
| function_calls/generic_inference_read_items_infers_from_instance_wire_args | y | - | - | - | all |  |
| function_calls/generic_inference_read_items_unbound_container_recovers_t_from_fields | y | - | - | - | all |  |
| function_calls/generic_inference_return_only_var_still_requires_binding | y | - | - | - | all |  |
| function_calls/generic_inference_second_of_infers_from_nested_generic | y | - | - | - | all |  |
| function_calls/generic_inference_second_of_unbound_instance_recovers_field_type | y | - | - | - | all |  |
| function_calls/generic_inference_tag_or_value_binds_generic_instance | y | - | - | - | all |  |
| function_calls/generic_inference_triple_choose_join_includes_concrete_class | y | - | - | - | all |  |
| function_calls/generic_inference_triple_choose_join_includes_enum_variant | y | - | - | - | all |  |
| function_calls/generic_inference_triple_choose_three_covariant_join | y | - | - | - | all |  |
| function_calls/generic_inference_two_typevar_union_is_uninferrable_rejects | y | - | - | - | all |  |
| function_calls/generic_inference_union_concrete_sibling_absorbs_value_binds_never | y | - | - | - | all |  |
| function_calls/generic_inference_union_null_actual_binds_never | y | - | - | - | all |  |
| function_calls/generic_inference_union_with_concrete_sibling_infers_typevar | y | - | - | - | all |  |
| function_calls/generic_inference_values_of_empty_map_requires_binding | y | - | - | - | python_pydantic2 | a dynamic host has no static value type for an empty map; the typed SDKs state theirs and round-trip |
| function_calls/generic_inference_values_of_nonempty_returns_values | y | - | - | - | all |  |
| function_calls/generic_inference_wrap_infers_and_returns_bound_generic | y | - | - | - | all |  |
| function_calls/generic_inference_wrap_infers_and_returns_generic | y | - | - | - | all |  |
| function_calls/generic_instances_never_type_argument | y | y | - | - | python_pydantic2, typescript_node | generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger) |
| function_calls/generic_instances_union_type_argument | y | y | - | - | python_pydantic2, typescript_node | generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger) |
| function_calls/generic_instances_union_written_in_another_order | y | y | - | - | python_pydantic2, typescript_node | generic instances with union and never arguments run in Python and TypeScript here (review/gap-ledger) |
| function_calls/generic_nullable_type_variables_preserve_every_pointer_boundary | - | - | - | y | all |  |
| function_calls/generic_receiver_and_static_helpers | - | - | - | y | all |  |
| function_calls/generic_return_only_type_arguments | - | - | - | y | all |  |
| function_calls/generic_union_input_and_engine_validation | - | - | - | y | all |  |
| function_calls/go_codegen_context_deadline | - | - | - | y | all |  |
| function_calls/go_codegen_default_argument_serialization_error_names_argument | - | - | - | y | all |  |
| function_calls/go_codegen_defaulted_argument_type_matrix | - | - | - | y | all |  |
| function_calls/go_codegen_defaulted_void | - | - | - | y | all |  |
| function_calls/go_codegen_option_name_collisions | - | - | - | y | all |  |
| function_calls/go_codegen_optional_arg_last_value_wins | - | - | - | y | all |  |
| function_calls/go_codegen_person_round_trip | - | - | - | y | all |  |
| function_calls/hello_world_returns_literal | - | - | - | y | all |  |
| function_calls/host_callable_cancellation_while_dispatched | - | - | - | y | all |  |
| function_calls/host_callable_class_argument | - | - | - | y | all |  |
| function_calls/host_callable_closed_union_containers_and_nominal_arms | - | - | - | y | all |  |
| function_calls/host_callable_closed_union_literal_optional_and_selected_empty_container_arms | - | - | - | y | all |  |
| function_calls/host_callable_closed_union_round_trips | - | - | - | y | all |  |
| function_calls/host_callable_declared_throw_is_catchable | - | - | - | y | all |  |
| function_calls/host_callable_failure_under_open_throws_is_catchable | - | - | - | y | all |  |
| function_calls/host_callable_hof_receives_a_baml_closure | y | y | y | - | all |  |
| function_calls/host_callable_late_and_uncaught_failures_release_native_identity | - | - | - | y | all |  |
| function_calls/host_callable_media_round_trip | - | - | - | y | all |  |
| function_calls/host_callable_nullable_optional_distinguishes_all_three_states | - | - | - | y | all |  |
| function_calls/host_callable_optional_arguments | - | - | - | y | all |  |
| function_calls/host_callable_optional_names_avoid_generated_and_projection_collisions | - | - | - | y | all |  |
| function_calls/host_callable_panic_does_not_cross_cgo_boundary | - | - | - | y | all |  |
| function_calls/host_callable_primitive_and_multiple_arguments | - | - | - | y | all |  |
| function_calls/host_callable_reentrant_call_does_not_deadlock | - | - | - | y | all |  |
| function_calls/host_callable_repeated_and_concurrent_reuse | - | - | - | y | all |  |
| function_calls/host_callable_structured_round_trips | - | - | - | y | all |  |
| function_calls/host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run | y | y | y | y | all |  |
| function_calls/host_callable_void_signatures | y | y | y | y | all |  |
| function_calls/host_callables_adopts_a_custom_thenable_exactly_once | - | y | - | - | all |  |
| function_calls/host_callables_async_callable_runs_to_completion | y | y | y | - | all |  |
| function_calls/host_callables_awaits_a_promise_returning_callback | - | y | - | - | all |  |
| function_calls/host_callables_baml_error_panicked_with_is_thrown_on | - | - | - | y | go | Go's completion classification of a BAML error a callback forwards by panicking with it |
| function_calls/host_callables_call_repeatedly_invokes_callback_n_times | y | y | y | - | all |  |
| function_calls/host_callables_call_repeatedly_with_zero_n_returns_empty_list | y | y | y | - | all |  |
| function_calls/host_callables_call_with_throwing_in_baml_catches_host_callable_error | y | y | y | - | all |  |
| function_calls/host_callables_class_callback_round_trips_pydantic_model | y | - | y | - | all |  |
| function_calls/host_callables_completes_through_the_metadata_fallback_for_a_hostile_thrown_object | - | y | - | - | all |  |
| function_calls/host_callables_delivers_a_single_supplied_optional_by_name_defaulting_the_rest | - | y | - | - | all |  |
| function_calls/host_callables_delivers_both_supplied_optionals_in_one_opts_object | - | y | - | - | all |  |
| function_calls/host_callables_forwarded_baml_error_is_held_to_the_declared_throws | - | - | - | y | go | Go's completion classification of a forwarded BAML error held to the declared throws type |
| function_calls/host_callables_forwarded_panic_stays_a_panic_under_a_declared_throws_class | - | - | - | y | go | pins a typed SDK's completion of a forwarded panic under a single-class throws |
| function_calls/host_callables_ignores_a_host_promise_settlement_after_its_outer_call_is_cancelled | - | y | - | - | all |  |
| function_calls/host_callables_int_return_callable_round_trip | y | y | y | - | all |  |
| function_calls/host_callables_lambda_round_trip | y | - | y | - | all |  |
| function_calls/host_callables_multiple_callable_keys_are_distinct | y | y | y | - | all |  |
| function_calls/host_callables_multiple_throws_in_flight_do_not_collide_in_registry | y | - | y | - | all |  |
| function_calls/host_callables_non_finite_json_result_is_a_contract_violation | - | - | - | y | go | Go's completion classification of a returned value that does not fit its declared type |
| function_calls/host_callables_omits_both_optionals_so_the_callback_s_own_defaults_apply | - | y | - | - | all |  |
| function_calls/host_callables_optional_args_all_set_deliver_both | y | - | y | - | all |  |
| function_calls/host_callables_optional_args_all_unset_apply_host_defaults | y | - | y | - | all |  |
| function_calls/host_callables_optional_args_partially_set_deliver_by_name | y | - | y | - | all |  |
| function_calls/host_callables_passes_a_generated_class_instance_into_the_callback | - | y | - | - | all |  |
| function_calls/host_callables_preserves_a_rejected_promise_reason_by_identity | - | y | - | - | all |  |
| function_calls/host_callables_preserves_an_error_whose_stack_is_not_a_string | - | y | - | - | all |  |
| function_calls/host_callables_preserves_arbitrary_thrown_js_values_without_hanging | - | y | - | - | all |  |
| function_calls/host_callables_preserves_number_kind_for_float_bigint_union | - | y | - | - | typescript_node | exercises JavaScript's distinct number and bigint host representations |
| function_calls/host_callables_preserves_same_realm_thrown_object_identity | - | y | - | - | all |  |
| function_calls/host_callables_release_fires_on_drop_of_callable | y | y | y | - | python_pydantic2, typescript_node, rust | callable release coverage depends on host weak-reference support and remains nondeterministic |
| function_calls/host_callables_resolves_integral_number_for_float_class_field | - | y | - | - | typescript_node | exercises the Node bridge's JavaScript number encoding in generated classes |
| function_calls/host_callables_resolves_integral_number_for_float_return | - | y | - | - | typescript_node | exercises the Node bridge's JavaScript number encoding for float host returns |
| function_calls/host_callables_returns_and_invokes_a_host_callable_nested_in_a_list | - | y | - | - | all |  |
| function_calls/host_callables_returns_and_invokes_a_nested_host_callable | - | y | - | - | all |  |
| function_calls/host_callables_round_trips_a_typed_baml_error_through_typed_catch_and_propagation | - | y | - | - | all |  |
| function_calls/host_callables_round_trips_an_arrow_function_callback | - | y | - | - | all |  |
| function_calls/host_callables_simple_sync_callable_returns_string | y | y | y | - | all |  |
| function_calls/host_callables_surfaces_a_throwing_callback_as_a_baml_error | - | y | - | - | all |  |
| function_calls/host_callables_surfaces_a_wrong_callback_return_type_as_host_contract_violation | - | y | - | - | all |  |
| function_calls/host_callables_throwing_async_callable_round_trips_original_python_exception | y | - | y | - | all |  |
| function_calls/host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields | y | - | y | y | all |  |
| function_calls/host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml | y | - | y | y | all |  |
| function_calls/host_callables_throwing_callable_custom_python_exception_round_trips_with_identity | y | - | y | - | all |  |
| function_calls/host_callables_throwing_callable_keyerror_round_trips_with_identity | y | - | y | - | all |  |
| function_calls/host_callables_throwing_callable_round_trips_original_python_exception | y | - | y | - | all |  |
| function_calls/host_callables_thrown_value_of_another_go_type_is_a_contract_violation | - | - | - | y | go | Go's completion classification of a value thrown as a Go type other than the declared one |
| function_calls/host_callables_throws_never_accepts_sync_and_async_callbacks_typescript_only | - | y | - | - | typescript_node | TypeScript callback typing regression for explicit throws never |
| function_calls/host_callables_two_arg_callable_unpacks_positional_args | y | y | y | - | all |  |
| function_calls/host_error_in_an_error_envelope_stays_usable | - | - | - | y | all |  |
| function_calls/host_supplied_json_supports_typed_narrowing | y | y | y | y | all | C# declares no function_calls suite (its native coverage is Rust-wrapped integration tests) |
| function_calls/host_value_back_decodes_after_baml_collects_garbage | - | - | y | y | all |  |
| function_calls/host_value_decoded_twice_is_one_value | - | - | - | y | all |  |
| function_calls/host_values_come_back_inside_a_list | - | - | y | y | all |  |
| function_calls/host_values_round_trip_as_the_same_value | - | - | y | y | all |  |
| function_calls/host_values_sent_again_stay_the_same_value | - | - | y | - | all |  |
| function_calls/host_values_sent_twice_are_one_value_to_baml | - | - | y | y | all |  |
| function_calls/instance_method_cancellation_returns_exact_context_error | - | - | - | y | all |  |
| function_calls/instance_method_media_receiver_default_and_ownership_round_trip | - | - | - | y | all |  |
| function_calls/instance_method_optional_arguments | - | - | - | y | all |  |
| function_calls/instance_method_throw_preserves_current_go_error_contract | - | - | - | y | all |  |
| function_calls/instance_methods_on_classes_round_trip | - | - | - | y | all |  |
| function_calls/instance_never_method_has_error_only_signature_and_returns_panic | - | - | - | y | all |  |
| function_calls/interface_methods_default_method | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_generic_interface_at_two_arguments | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_own_method_keeps_the_plain_name | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_plain_method | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_plain_method_async | y | - | - | - | python_pydantic2 | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_tcp_stream_read_write | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_two_interfaces_clash | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_upcast_refuses_another_interface | y | y | - | - | python_pydantic2, typescript_node | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_view_async | y | - | - | - | python_pydantic2 | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/interface_methods_view_static_type | y | - | - | - | python_pydantic2 | interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md) |
| function_calls/invalid_controls_rejected | y | y | - | - | all |  |
| function_calls/invalid_function_arguments_surface_baml_error | - | - | - | y | all |  |
| function_calls/invalid_timeout_rejected | y | y | y | - | all |  |
| function_calls/invocation_lifecycle | - | - | - | y | all |  |
| function_calls/invocation_options | - | - | - | y | all |  |
| function_calls/invocation_surfaces | - | - | - | y | all |  |
| function_calls/json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result | y | y | y | y | all |  |
| function_calls/json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument | y | y | y | y | all |  |
| function_calls/json_returned_from_host_callback_supports_typed_narrowing | y | y | y | y | all | C# declares no function_calls suite (its native coverage is Rust-wrapped integration tests) |
| function_calls/late_callback_keeps_async_local_storage_after_abort_typescript_only | - | y | - | - | typescript_node | Node callback Promises can outlive an aborted SDK waiter |
| function_calls/legacy_controls_rejected | y | y | - | - | all |  |
| function_calls/linking_the_sdk_leaves_serde_json_features_alone | - | - | y | - | rust | cargo feature unification is Rust-only |
| function_calls/live_token_cancels_after_admission | y | y | - | - | all |  |
| function_calls/main_hello_world_returns_literal | y | - | y | - | all |  |
| function_calls/main_rejects_mistyped_int_argument | y | y | - | - | python_pydantic2, typescript_node | statically typed SDKs cannot pass a mistyped argument |
| function_calls/main_returns_the_literal_async | - | y | - | - | all |  |
| function_calls/main_returns_the_literal_sync | - | y | - | - | all |  |
| function_calls/main_round_trips_a_single_positional_argument | - | y | - | - | all |  |
| function_calls/main_round_trips_ints_bools_strings_and_floats | - | y | - | - | all |  |
| function_calls/main_single_required_arg_round_trips | y | - | y | - | all |  |
| function_calls/method_generated_name_collisions_stay_callable | - | - | - | y | all |  |
| function_calls/method_self_all_supported_positions_round_trip | - | - | - | y | all |  |
| function_calls/methods_accept_controls | y | y | y | - | all |  |
| function_calls/methods_accept_controls_async | y | y | y | - | all |  |
| function_calls/methods_on_classes_create_constructs_a_greeter_async_plus_sync | - | y | - | - | all |  |
| function_calls/methods_on_classes_exposes_sync_plus_async_bindings_for_both_flavors | - | y | - | - | all |  |
| function_calls/methods_on_classes_greet_arg_echoes_a_non_self_argument_async_plus_sync | - | y | - | - | all |  |
| function_calls/methods_on_classes_instance_greet_async_with_arg_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_instance_greet_with_arg_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_instance_who_async_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_instance_who_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_method_bindings_exist | y | - | y | - | all |  |
| function_calls/methods_on_classes_static_create_async_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_static_create_round_trips | y | - | y | - | all |  |
| function_calls/methods_on_classes_who_returns_a_field_off_self_async_plus_sync | - | y | - | - | all |  |
| function_calls/native_closure_can_cross_sync_and_async_entries_typescript_only | - | y | - | - | typescript_node | Node sync calls support native closures whose captures need no host dispatch |
| function_calls/nested_functions_call_the_field | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nested_functions_csv_reader_with_on_skip | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nested_functions_host_function_inside_a_class | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nested_functions_list_elements | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nested_functions_optional_field | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nested_functions_send_the_instance_back | y | y | - | - | python_pydantic2, typescript_node | nested function values run in Rust, Go, Python and TypeScript (review/nested-functions.md) |
| function_calls/nil_host_callable_fails_before_dispatch | - | - | - | y | all |  |
| function_calls/omitted_argument_is_not_null | y | y | y | - | all |  |
| function_calls/optional_args_async_samples | y | y | y | - | all |  |
| function_calls/optional_args_covers_static_and_instance_optional_args | - | y | - | - | all |  |
| function_calls/optional_args_covers_the_runtime_matrix | - | y | - | - | all |  |
| function_calls/optional_args_negative_runtime_cases_reject | y | - | y | - | all |  |
| function_calls/optional_args_opt_box_method_matrix | y | - | y | - | all |  |
| function_calls/optional_args_python_unset_and_none_differ_in_one_call | y | - | y | - | all |  |
| function_calls/optional_args_rejects_invalid_runtime_calls_that_bypass_types | - | y | - | - | all |  |
| function_calls/optional_args_runtime_matrix | y | - | y | y | all |  |
| function_calls/optional_args_treats_undefined_as_omitted_and_keeps_null_distinct | - | y | - | - | all |  |
| function_calls/options_snapshot_when_coroutine_starts_python_only | y | - | - | - | all |  |
| function_calls/parse_json_successful_value_uses_generated_json_projection | - | - | - | y | all |  |
| function_calls/pre_aborted_call_does_not_dispatch_callback_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/pre_aborted_native_signal_does_not_enter_callback_typescript_only | - | y | - | - | all |  |
| function_calls/pre_cancelled_call_does_not_enter_callback | y | y | y | - | all |  |
| function_calls/projection_broken_bound_refused | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_generic_implementor | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_list | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_parameter | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_take_any_async | y | y | y | - | python_pydantic2, typescript_node, rust | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_take_any_count_source | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_take_any_text_source | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/projection_take_pinned | y | y | y | y | all | `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md) |
| function_calls/promise_all_failure_with_explicit_sibling_abort_preserves_error_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/promise_callback_preserves_async_local_storage_across_suspension_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/raises_async_sibling_also_has_raises | y | - | y | - | all |  |
| function_calls/raises_imports | - | - | y | - | all |  |
| function_calls/raises_imports_symbols_reachable | y | - | - | - | all |  |
| function_calls/raises_inferred_contract_without_clause_still_raises | y | - | y | - | all |  |
| function_calls/raises_method_raises_block_in_pyi | y | - | y | - | all |  |
| function_calls/raises_non_throwing_function_has_no_raises_block | y | - | y | - | all |  |
| function_calls/raises_single_throws | y | - | y | - | all |  |
| function_calls/raises_summary_precedes_raises_block | y | - | y | - | all |  |
| function_calls/raises_union_throws_lists_all_names | y | - | y | - | all |  |
| function_calls/references_a_callback_receives_and_returns_the_instance | y | y | y | y | all |  |
| function_calls/references_a_field_holds_the_instance | y | y | y | y | all |  |
| function_calls/references_a_returned_instance_passed_back_is_the_same_instance | y | y | y | y | all |  |
| function_calls/references_a_union_selects_the_instance_arm | y | y | y | y | all |  |
| function_calls/references_containers_hold_the_instance | y | y | y | y | all |  |
| function_calls/references_one_engine_instance_is_one_reference | y | y | y | y | all |  |
| function_calls/reflected_type_closed_dynamic_unions_and_callback | - | - | - | y | all |  |
| function_calls/reflected_type_composes_through_optional_containers_and_classes | - | - | - | y | all |  |
| function_calls/reflected_type_primitive_literal_and_nominal_descriptors | - | - | - | y | all |  |
| function_calls/reflected_type_top_level_and_runtime_produced_values | - | - | - | y | all |  |
| function_calls/repeated_abort_does_not_interrupt_async_callback_cleanup_python_only | y | - | - | - | python_pydantic2 | Python callback cancellation under an explicit controller |
| function_calls/repeated_cooperative_abort_does_not_interrupt_callback_cleanup_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/repeated_dispatches_each_start_with_entry_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/repeated_dispatches_each_start_with_entry_context_python_only | y | - | - | - | python_pydantic2 | Python ContextVar isolation between dispatch tasks |
| function_calls/repeated_dispatches_invoke_callback_in_order | y | y | - | - | all |  |
| function_calls/retained_callback_uses_invocation_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/retained_host_callback_uses_later_invocations_application_context_python_only | y | - | - | - | python_pydantic2 | Python callback task and event loop ownership |
| function_calls/returned_callable_accepts_controls | y | y | y | - | all |  |
| function_calls/returned_callable_accepts_controls_async | - | - | y | - | all |  |
| function_calls/returned_closure_preserves_callback_error_and_remains_reusable | y | y | - | - | all |  |
| function_calls/returned_closure_retains_host_callback | y | y | - | - | all |  |
| function_calls/reused_callback_uses_current_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/runtime_executes_the_generated_sdk_in_node | - | y | - | - | all |  |
| function_calls/runtime_imports_the_generated_sdk_in_the_configured_runtime | - | y | - | - | all |  |
| function_calls/same_callback_recurses_through_baml | y | y | - | - | all |  |
| function_calls/same_callback_recurses_through_baml_without_reusing_an_entry_python_only | y | - | - | - | python_pydantic2 | sync callback re-entry differs between Python and Node |
| function_calls/same_named_throws_ok_passes_through | - | - | y | - | rust | validates Rust-specific throws variant naming |
| function_calls/same_named_throws_selects_the_json_parse_error | - | - | y | - | rust | validates Rust-specific throws variant naming |
| function_calls/same_named_throws_selects_the_stdlib_parse_error | - | - | y | - | rust | validates Rust-specific throws variant naming |
| function_calls/single_required_arg_round_trips | - | - | - | y | all |  |
| function_calls/static_method_errors_never_cancellation_and_collision_names | - | - | - | y | all |  |
| function_calls/static_method_media_json_type_and_rust_type_round_trips | - | - | - | y | all |  |
| function_calls/static_method_required_default_and_structured_round_trips | - | - | - | y | all |  |
| function_calls/stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points | y | y | y | - | all |  |
| function_calls/stdlib_entrypoints_native_argv_callable_as_entry_point | y | - | y | - | all |  |
| function_calls/stdlib_entrypoints_native_baml_sys_argv_is_callable_as_an_entry_point | - | y | - | - | all |  |
| function_calls/stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point | y | y | y | - | all |  |
| function_calls/stdlib_error_surfaces_as_go_error | - | - | - | y | all |  |
| function_calls/suspended_callback_survives_gc_until_cancellation_cleanup_finishes_python_only | y | - | - | - | python_pydantic2 | asyncio tasks retain callback bodies until actual completion |
| function_calls/sync_call_returns_null | - | - | - | y | all |  |
| function_calls/sync_callback_can_run_async_baml_with_its_own_application_loop_python_only | y | - | - | - | python_pydantic2 | Node cannot synchronously drive an application loop |
| function_calls/sync_callback_inherits_call_time_async_local_storage_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/sync_callback_inherits_call_time_context_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_callback_of_async_entry_reenters_sync_baml_python_only | y | - | - | - | python_pydantic2 | sync callback re-entry differs between Python and Node |
| function_calls/sync_callback_of_async_entry_runs_on_originating_loop_thread_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_callback_of_async_entry_runs_on_originating_loop_thread_typescript_only | - | y | - | - | typescript_node | Node event loop, AsyncLocalStorage, or cooperative Promise cancellation |
| function_calls/sync_callback_reenters_sync_baml_python_only | y | - | - | - | python_pydantic2 | sync callback re-entry differs between Python and Node |
| function_calls/sync_callback_runs_on_sync_callers_thread_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_cancel_via_context | - | - | - | y | all |  |
| function_calls/sync_entry_async_callback_copies_context_across_suspension_python_only | y | - | - | - | python_pydantic2 | Python ContextVar semantics with a bridge-owned loop |
| function_calls/sync_entry_async_callback_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_entry_in_running_loop_with_sync_callback_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_entry_sync_callback_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/sync_retained_closure_rejects_before_dispatch_typescript_only | - | y | - | - | typescript_node | Node cannot run JS callbacks while a sync native call blocks its event loop |
| function_calls/task_factory_failure_completes_dispatch_and_preserves_exception_python_only | y | - | - | - | python_pydantic2 | Python asyncio task factory failures during dispatch |
| function_calls/taskgroup_failure_cancels_sibling_baml_call_and_preserves_error_python_only | y | - | - | - | python_pydantic2 | Python callback task and event loop ownership |
| function_calls/timeout_upper_bound_accepted | y | y | y | - | all |  |
| function_calls/to_thread_sync_entry_inherits_copied_application_context_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/two_application_loops_on_two_threads_share_callback_without_rerouting_python_only | y | - | - | - | python_pydantic2 | Python thread, event loop, and ContextVar semantics |
| function_calls/unhandled_spawn_error_uses_host_default | - | - | - | y | go | requires subprocess-level SDK harness support |
| function_calls/union_throws_preserves_concrete_class_identity | - | - | - | y | all |  |
| function_calls/unknown_control_rejected | y | y | - | - | all |  |
| function_calls/unpolled_future_starts_nothing_rust_only | - | - | y | - | rust | Rust task scopes and lazy future cancellation are specific to Rust |
| function_calls/unset_and_none_differ_in_one_call | - | - | - | y | all |  |
| function_calls/user_panic_surfaces_as_go_error_without_panicking | - | - | - | y | all |  |
| function_calls/user_throw_surfaces_declared_class_identity | - | - | - | y | all |  |
| function_calls/zero_timeout_does_not_enter_callback | y | y | y | - | all |  |
| native_edges/native_edges_generated_package_builds | - | - | - | y | go | a build check of the package the Go native back end generates, which no other SDK has |
| package_edges/compile_cross_package_types_compile | - | - | - | y | all |  |
| type_shapes/alias_container_composition_and_defaults | - | - | - | y | all |  |
| type_shapes/alias_package_scope_collisions_compile_and_run | - | - | - | y | all |  |
| type_shapes/aliases_round_trip_alias_container | y | y | y | - | all |  |
| type_shapes/aliases_round_trip_rec_list | y | y | y | y | all |  |
| type_shapes/aliases_round_trip_string_list | y | y | y | - | all |  |
| type_shapes/class_refs_make_outer | y | y | y | - | all |  |
| type_shapes/class_refs_round_trip_async_by_value_or_reference_rust_only | - | - | y | - | rust | Rust class parameters take `impl Borrow<Class>`, so callers pass a value or a reference |
| type_shapes/class_refs_round_trip_by_value_or_reference_rust_only | - | - | y | - | rust | Rust class parameters take `impl Borrow<Class>`, so callers pass a value or a reference |
| type_shapes/class_refs_round_trip_inner | y | y | y | - | all |  |
| type_shapes/class_refs_round_trip_outer | y | y | y | - | all |  |
| type_shapes/closed_union_zero_value_returns_an_input_error | - | - | - | y | all |  |
| type_shapes/complex_models_round_trip_complex_profile_accepts_plain_object_literals_no_class_constructors | - | y | - | - | all |  |
| type_shapes/complex_models_round_trip_complex_profile_preserves_deeply_nested_mixed_shape_class | y | y | y | - | all |  |
| type_shapes/container_recursive_class_round_trip | - | - | - | y | all |  |
| type_shapes/declared_enum_functions_and_class_round_trip | - | - | - | y | all |  |
| type_shapes/deep_namespace_thing_reachable | - | - | - | y | all |  |
| type_shapes/defaulted_enum_argument_and_invalid_values | - | - | - | y | all |  |
| type_shapes/dynamic_class_union_field_round_trips_through_generic_decode | - | - | - | y | go | Go-only generic decoding of class unions. |
| type_shapes/dynamic_class_union_field_round_trips_through_generic_list_decode | - | - | - | y | go | Go-only generic decoding of class unions. |
| type_shapes/dynamic_class_union_field_round_trips_through_typed_decode | - | - | - | y | go | Go-only generic decoding of class unions. |
| type_shapes/dynamic_union_accepts_natural_go_integers | - | - | - | y | all |  |
| type_shapes/dynamic_union_candidates_round_trip_as_concrete_go_values | - | - | - | y | all |  |
| type_shapes/dynamic_union_delegates_semantic_validation_to_baml | - | - | - | y | all |  |
| type_shapes/dynamic_union_nested_containers_round_trip | - | - | - | y | all |  |
| type_shapes/dynamic_union_of_containers_uses_selected_type_metadata | - | - | - | y | all |  |
| type_shapes/dynamic_union_rejects_unserializable_go_values_in_bridge | - | - | - | y | all |  |
| type_shapes/enum_composition_matrix_round_trip | - | - | - | y | all |  |
| type_shapes/enum_package_scope_collisions_compile_and_run | - | - | - | y | all |  |
| type_shapes/enums_pick_positive | y | y | y | - | all |  |
| type_shapes/enums_pick_sentiment | y | y | y | - | all |  |
| type_shapes/enums_round_trip_enums | y | y | y | - | all |  |
| type_shapes/enums_round_trip_sentiment | y | y | y | - | all |  |
| type_shapes/enums_round_trip_sentiment_positive | y | y | y | - | all |  |
| type_shapes/every_supported_leaf_through_lists_and_maps | - | - | - | y | all |  |
| type_shapes/forward_refs_round_trip_g_node_int | y | y | y | - | all |  |
| type_shapes/forward_refs_round_trip_other | y | y | y | - | all |  |
| type_shapes/forward_refs_round_trip_rec_list | y | y | y | - | all |  |
| type_shapes/forward_refs_round_trip_rec_list_with_other | y | y | y | y | all |  |
| type_shapes/generic_generic | y | y | y | - | all |  |
| type_shapes/generic_generic_wrapper_get_value | y | - | y | - | all |  |
| type_shapes/generic_wrapper_get_value | - | - | - | y | all |  |
| type_shapes/generics_round_trip_box_int | y | y | y | - | all |  |
| type_shapes/generics_round_trip_differing_instantiation | y | y | y | - | all |  |
| type_shapes/generics_round_trip_generic_binary_tree_int | y | y | y | - | all |  |
| type_shapes/generics_round_trip_generic_linked_list_int | y | y | y | - | all |  |
| type_shapes/generics_round_trip_nested_generics | y | y | y | - | all |  |
| type_shapes/generics_round_trip_wrapper_int | y | y | y | - | all |  |
| type_shapes/handles_baml_fs_open_returns_a_typed_file_handle | - | y | - | - | all |  |
| type_shapes/handles_file_cursor_state_persists_across_calls | y | y | y | - | all |  |
| type_shapes/handles_http_get_response_fields_and_methods | y | y | y | - | all |  |
| type_shapes/handles_image_from_base64_roundtrips_payload | y | y | y | - | all |  |
| type_shapes/handles_open_file_returns_file_handle | y | - | y | - | all |  |
| type_shapes/host_created_media_round_trips_through_optional_list | y | - | - | - | python_pydantic2 | validates Python host-created media wrapper encoding |
| type_shapes/host_from_file_reads_now_and_keeps_the_base_name | y | - | - | - | python_pydantic2 | validates the Python media wrapper's from_file, which is BAML's from_file |
| type_shapes/json_interchange_a_member_behind_an_alias_keeps_its_tag | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_a_member_whose_tag_matches_but_fields_do_not_is_an_error | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_a_tag_holding_another_string_is_not_the_class | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_a_tag_of_the_fallbacks_kind_reaches_the_fallback | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_an_object_no_member_matches_is_the_fallback_as_sent | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_an_object_with_no_tag_is_an_error | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_an_optional_literal_is_checked_and_left_out | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_both_reject_what_baml_rejects | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_deserialize_matches_baml | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_flattened_keys_are_kept_and_a_declared_field_wins | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_json_fields_match_baml | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_optional_fields_may_be_absent_or_null | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_renamed_keys_and_tags_match_baml | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_serialize_matches_baml | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_serialize_matches_baml_outside_a_class | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_unions_take_the_first_arm_that_fits | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/json_interchange_unset_fields_are_left_out_and_nested_unions_keep_their_member | - | - | y | - | rust | validates the Rust SDK's optional serde impls |
| type_shapes/lists_round_trip_empty_list | y | y | y | - | all |  |
| type_shapes/lists_round_trip_ints | y | y | y | - | all |  |
| type_shapes/lists_round_trip_list_container | y | y | y | - | all |  |
| type_shapes/lists_round_trip_optional_strings | y | y | y | - | all |  |
| type_shapes/lists_round_trip_union_list | y | y | y | - | all |  |
| type_shapes/literals_return_literals | y | y | y | - | all |  |
| type_shapes/literals_round_trip_flag_mixed_literal_union | y | - | y | - | all |  |
| type_shapes/literals_round_trip_literal42 | y | y | y | - | all |  |
| type_shapes/literals_round_trip_literal_draft | y | y | y | - | all |  |
| type_shapes/literals_round_trip_literal_escaped | y | y | y | - | all |  |
| type_shapes/literals_round_trip_literal_false | y | y | y | - | all |  |
| type_shapes/literals_round_trip_literal_true | y | y | y | - | all |  |
| type_shapes/literals_round_trip_literals | y | y | y | - | all |  |
| type_shapes/lorem_resume_reachable | - | - | - | y | all |  |
| type_shapes/main_all_namespaces_reachable | y | y | y | - | all |  |
| type_shapes/main_deep_namespace_thing_reachable | y | y | y | - | all |  |
| type_shapes/main_generated_models_ignore_extra_fields | y | - | - | - | python_pydantic2 | validates Python Pydantic extra-field compatibility |
| type_shapes/main_lorem_resume_reachable | y | y | y | - | all |  |
| type_shapes/main_root_foo_reachable | y | y | y | - | all |  |
| type_shapes/main_root_imports_cleanly | y | y | y | - | all |  |
| type_shapes/main_runtime_owned_builtin_leaves_expose_their_public_names | - | y | - | - | all |  |
| type_shapes/make_foo | - | - | - | y | all |  |
| type_shapes/make_outer | - | - | - | y | all |  |
| type_shapes/maps_round_trip_enum_keyed_map | - | y | - | - | all |  |
| type_shapes/maps_round_trip_list_valued_map | y | y | y | - | all |  |
| type_shapes/maps_round_trip_map_container | - | y | - | - | all |  |
| type_shapes/maps_round_trip_resume | y | y | y | - | all |  |
| type_shapes/maps_round_trip_sentiment | y | y | y | - | all |  |
| type_shapes/maps_round_trip_simple_map | y | y | y | - | all |  |
| type_shapes/media_constructors_and_accessors | - | - | - | y | all |  |
| type_shapes/media_nested_optional_and_containers | - | - | - | y | all |  |
| type_shapes/media_return_and_round_trip_all_kinds | - | - | - | y | all |  |
| type_shapes/media_return_audio | y | - | y | - | all |  |
| type_shapes/media_return_audio_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_return_image | y | - | y | - | all |  |
| type_shapes/media_return_image_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_return_pdf | y | - | y | - | all |  |
| type_shapes/media_return_pdf_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_return_video | y | - | y | - | all |  |
| type_shapes/media_return_video_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_round_trip_all_media | y | y | - | y | all |  |
| type_shapes/media_round_trip_audio | y | - | y | - | all |  |
| type_shapes/media_round_trip_audio_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_round_trip_image | y | - | y | - | all |  |
| type_shapes/media_round_trip_image_can_reuse_the_same_wrapper | - | y | - | - | all |  |
| type_shapes/media_round_trip_media | y | - | y | - | all |  |
| type_shapes/media_round_trip_media_or_image_class | y | y | - | y | all |  |
| type_shapes/media_round_trip_media_preserves_all_four_media_fields | - | y | - | - | all |  |
| type_shapes/media_round_trip_pdf | y | - | y | - | all |  |
| type_shapes/media_round_trip_pdf_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_round_trip_video | y | - | y | - | all |  |
| type_shapes/media_round_trip_video_preserves_url_and_mime | - | y | - | - | all |  |
| type_shapes/media_uses_the_runtime_owned_wrapper_constructors | - | y | - | - | all |  |
| type_shapes/nested_class_round_trip | - | - | - | y | all |  |
| type_shapes/no_op | - | - | - | y | all |  |
| type_shapes/nullable_class_fields_round_trip | - | - | - | y | all |  |
| type_shapes/nullable_container_boundaries_round_trip | - | - | - | y | all |  |
| type_shapes/nullable_container_fields_round_trip | - | - | - | y | all |  |
| type_shapes/nullable_recursive_classes_round_trip | - | - | - | y | all |  |
| type_shapes/opaque_rust_type_default_and_host_callback_positions | - | - | - | y | all |  |
| type_shapes/opaque_rust_type_nested_containers_classes_and_null | - | - | - | y | all |  |
| type_shapes/opaque_rust_type_round_trips_and_remains_reusable | - | - | - | y | all |  |
| type_shapes/optional_constructor_leaves_optional_fields_none_rust_only | - | - | y | - | rust | exercises the Rust struct constructor and struct update syntax |
| type_shapes/optional_constructor_with_struct_update_survives_new_optional_fields_rust_only | - | - | y | - | rust | exercises the Rust struct constructor and struct update syntax |
| type_shapes/optional_omitted_nullable_keys_read_as_null | - | y | - | - | typescript_node | TypeScript object literals and constructor inits may leave nullable keys out |
| type_shapes/optional_omitted_required_key_is_rejected | - | y | - | - | typescript_node | only TypeScript has a type-level check that a required key is present |
| type_shapes/optional_round_trip_optional_container | y | y | y | - | all |  |
| type_shapes/optional_round_trip_optional_int | y | y | y | - | all |  |
| type_shapes/optional_round_trip_optional_resume | y | y | y | - | all |  |
| type_shapes/optional_round_trip_optional_union | y | y | y | - | all |  |
| type_shapes/optional_round_trip_resume | y | y | y | - | all |  |
| type_shapes/optional_top_level_round_trips | - | - | - | y | all |  |
| type_shapes/overlapping_list_arms_preserve_exact_kind_for_empty_and_nonempty_values | - | - | - | y | all |  |
| type_shapes/overlapping_literal_arms_round_trip_with_exact_kind | - | - | - | y | all |  |
| type_shapes/overlapping_map_arms_preserve_exact_kind_for_empty_and_nonempty_values | - | - | - | y | all |  |
| type_shapes/pick_positive | - | - | - | y | all |  |
| type_shapes/pick_sentiment | - | - | - | y | all |  |
| type_shapes/primitive_class_round_trip | - | - | - | y | all |  |
| type_shapes/primitive_literal_union_constructors_round_trip_with_exact_kind_and_value | - | - | - | y | all |  |
| type_shapes/primitives_return_bigint | y | - | - | - | all |  |
| type_shapes/primitives_return_bool | y | y | y | - | all |  |
| type_shapes/primitives_return_float | y | y | y | - | all |  |
| type_shapes/primitives_return_int | y | y | y | - | all |  |
| type_shapes/primitives_return_null | y | y | y | - | all |  |
| type_shapes/primitives_return_string | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_bigint | y | - | - | - | all |  |
| type_shapes/primitives_round_trip_bool | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_float | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_float_accepts_int | y | - | y | - | all |  |
| type_shapes/primitives_round_trip_int | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_null | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_primitives | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_primitives_float_field_accepts_int | y | - | y | - | all |  |
| type_shapes/primitives_round_trip_string | y | y | y | - | all |  |
| type_shapes/primitives_round_trip_uint8_array | y | y | y | - | all |  |
| type_shapes/recursion_int_binary_tree_deeper_than_the_wire_is_refused | y | y | y | y | all |  |
| type_shapes/recursion_round_trip_int_binary_tree | y | y | y | - | all |  |
| type_shapes/recursion_round_trip_mutual_recursion | y | y | y | - | all |  |
| type_shapes/recursion_round_trip_scc_t1_t2_t3 | y | y | y | - | all |  |
| type_shapes/recursion_round_trip_scc_t4_t5_t6 | y | y | y | - | all |  |
| type_shapes/required_container_round_trips | - | - | - | y | all |  |
| type_shapes/return_bool | - | - | - | y | all |  |
| type_shapes/return_float | - | - | - | y | all |  |
| type_shapes/return_int | - | - | - | y | all |  |
| type_shapes/return_literals | - | - | - | y | all |  |
| type_shapes/return_null | - | - | - | y | all |  |
| type_shapes/return_string | - | - | - | y | all |  |
| type_shapes/root_foo_reachable | - | - | - | y | all |  |
| type_shapes/root_imports_cleanly | - | - | - | y | all |  |
| type_shapes/round_trip_bool | - | - | - | y | all |  |
| type_shapes/round_trip_box_int | - | - | - | y | all |  |
| type_shapes/round_trip_complex_profile_preserves_deeply_nested_mixed_shape_class | - | - | - | y | all |  |
| type_shapes/round_trip_dedup | - | - | - | y | all |  |
| type_shapes/round_trip_deep | - | - | - | y | all |  |
| type_shapes/round_trip_deep_thing_from_a | - | - | - | y | all |  |
| type_shapes/round_trip_deep_thing_from_lorem | - | - | - | y | all |  |
| type_shapes/round_trip_differing_instantiation | - | - | - | y | all |  |
| type_shapes/round_trip_empty_list | - | - | - | y | all |  |
| type_shapes/round_trip_enums | - | - | - | y | all |  |
| type_shapes/round_trip_fizz_buzz_foo_bar | - | - | - | y | all |  |
| type_shapes/round_trip_fizz_foo_bar | - | - | - | y | all |  |
| type_shapes/round_trip_float | - | - | - | y | all |  |
| type_shapes/round_trip_float_accepts_int_constant | - | - | - | y | all |  |
| type_shapes/round_trip_foo | - | - | - | y | all |  |
| type_shapes/round_trip_foo_bar | - | - | - | y | all |  |
| type_shapes/round_trip_forward_ref_g_node_int | - | - | - | y | all |  |
| type_shapes/round_trip_forward_ref_other | - | - | - | y | all |  |
| type_shapes/round_trip_generic_binary_tree_int | - | - | - | y | all |  |
| type_shapes/round_trip_generic_linked_list_int | - | - | - | y | all |  |
| type_shapes/round_trip_inner | - | - | - | y | all |  |
| type_shapes/round_trip_int | - | - | - | y | all |  |
| type_shapes/round_trip_int_binary_tree | - | - | - | y | all |  |
| type_shapes/round_trip_ints | - | - | - | y | all |  |
| type_shapes/round_trip_ipsum | - | - | - | y | all |  |
| type_shapes/round_trip_list_container | - | - | - | y | all |  |
| type_shapes/round_trip_list_valued_map | - | - | - | y | all |  |
| type_shapes/round_trip_literal42 | - | - | - | y | all |  |
| type_shapes/round_trip_literal_draft | - | - | - | y | all |  |
| type_shapes/round_trip_literal_escaped | - | - | - | y | all |  |
| type_shapes/round_trip_literal_false | - | - | - | y | all |  |
| type_shapes/round_trip_literal_true | - | - | - | y | all |  |
| type_shapes/round_trip_literals | - | - | - | y | all |  |
| type_shapes/round_trip_lorem_resume | - | - | - | y | all |  |
| type_shapes/round_trip_lorem_resume_from_ipsum | - | - | - | y | all |  |
| type_shapes/round_trip_map_resume | - | - | - | y | all |  |
| type_shapes/round_trip_map_sentiment | - | - | - | y | all |  |
| type_shapes/round_trip_mutual_recursion | - | - | - | y | all |  |
| type_shapes/round_trip_nested_generics | - | - | - | y | all |  |
| type_shapes/round_trip_null | - | - | - | y | all |  |
| type_shapes/round_trip_null_to_end | - | - | - | y | all |  |
| type_shapes/round_trip_optional_container | - | - | - | y | all |  |
| type_shapes/round_trip_optional_int | - | - | - | y | all |  |
| type_shapes/round_trip_optional_plus_null | - | - | - | y | all |  |
| type_shapes/round_trip_optional_resume | - | - | - | y | all |  |
| type_shapes/round_trip_optional_strings | - | - | - | y | all |  |
| type_shapes/round_trip_optional_union | - | - | - | y | all |  |
| type_shapes/round_trip_outer | - | - | - | y | all |  |
| type_shapes/round_trip_primitives | - | - | - | y | all |  |
| type_shapes/round_trip_primitives_float_field_accepts_int_constant | - | - | - | y | all |  |
| type_shapes/round_trip_required_resume | - | - | - | y | all |  |
| type_shapes/round_trip_resume_or_http_response | - | - | - | y | all |  |
| type_shapes/round_trip_root_foo_from_ab | - | - | - | y | all |  |
| type_shapes/round_trip_root_foo_from_lorem | - | - | - | y | all |  |
| type_shapes/round_trip_scct1_t2_t3 | - | - | - | y | all |  |
| type_shapes/round_trip_scct4_t5_t6 | - | - | - | y | all |  |
| type_shapes/round_trip_sentiment | - | - | - | y | all |  |
| type_shapes/round_trip_sentiment_positive | - | - | - | y | all |  |
| type_shapes/round_trip_simple_map | - | - | - | y | all |  |
| type_shapes/round_trip_singleton_unwrap | - | - | - | y | all |  |
| type_shapes/round_trip_string | - | - | - | y | all |  |
| type_shapes/round_trip_string_list | - | - | - | y | all |  |
| type_shapes/round_trip_thing_from_ab | - | - | - | y | all |  |
| type_shapes/round_trip_uint8_array | - | - | - | y | all |  |
| type_shapes/round_trip_union_container | - | - | - | y | all |  |
| type_shapes/round_trip_union_list | - | - | - | y | all |  |
| type_shapes/round_trip_union_t | - | - | - | y | all |  |
| type_shapes/round_trip_wrapper_int | - | - | - | y | all |  |
| type_shapes/routing_make_foo | y | y | y | - | all |  |
| type_shapes/routing_round_trip_deep_thing_from_a | y | y | y | - | all |  |
| type_shapes/routing_round_trip_deep_thing_from_lorem | y | y | y | - | all |  |
| type_shapes/routing_round_trip_foo | y | y | y | - | all |  |
| type_shapes/routing_round_trip_lorem_resume_from_ipsum | y | y | y | - | all |  |
| type_shapes/routing_round_trip_resume | y | y | y | - | all |  |
| type_shapes/routing_round_trip_resume_or_http_response | y | y | - | - | all |  |
| type_shapes/routing_round_trip_root_foo | y | y | y | - | all |  |
| type_shapes/routing_round_trip_root_foo_from_ab | y | y | y | - | all |  |
| type_shapes/routing_round_trip_thing_from_ab | y | y | y | - | all |  |
| type_shapes/sdk_works_nested_in_an_application_package_python_only | y | - | - | - | python_pydantic2 | Python packages nest by import path; other SDKs name their package at generation |
| type_shapes/sdk_works_when_copied_under_another_name_python_only | y | - | - | - | python_pydantic2 | Python packages nest by import path; other SDKs name their package at generation |
| type_shapes/supported_namespaces_reachable | - | - | - | y | all |  |
| type_shapes/symbol_collisions_round_trip_deep | y | y | y | - | all |  |
| type_shapes/symbol_collisions_round_trip_fizz_buzz_foo_bar | y | y | y | - | all |  |
| type_shapes/symbol_collisions_round_trip_fizz_foo_bar | y | y | y | - | all |  |
| type_shapes/symbol_collisions_round_trip_foo_bar | y | y | y | - | all |  |
| type_shapes/symbol_collisions_round_trip_ipsum | y | y | y | - | all |  |
| type_shapes/transparent_alias_functions_round_trip | - | - | - | y | all |  |
| type_shapes/tuples_array_fitting_tuple_and_list_is_tuple | - | y | - | - | typescript_node | only a TypeScript array is both a list and a tuple |
| type_shapes/tuples_callback_forwards_a_thrown_tuple_under_its_carried_type | - | - | - | y | go | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_callback_rejects_a_wrong_tuple_result | y | - | - | - | python_pydantic2 | Python's untyped callbacks can return a wrong-shaped tuple |
| type_shapes/tuples_cross_by_copy | - | - | y | - | all |  |
| type_shapes/tuples_dynamic_value_decodes_as_a_tuple | - | - | - | y | go | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_dynamic_value_keeps_carried_type | y | y | - | - | python_pydantic2, typescript_node | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_failing_return_gives_zero_values_and_the_error | - | - | - | y | go | Go-only: a failing expanded tuple return yields zero values beside the error |
| type_shapes/tuples_function_handle_round_trip | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_host_callback_args_and_results | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_make_swap_and_index | y | y | y | - | python_pydantic2, typescript_node, rust | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_method_round_trip | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_plain_list_stands_in_at_a_tuple_slot | y | - | - | - | python_pydantic2 | only Python and Java accept a plain list at a tuple slot |
| type_shapes/tuples_reflected_type_token | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_return_expands_to_one_result_per_slot | - | - | - | y | go | Go-only: a tuple return expands to one Go result per slot |
| type_shapes/tuples_round_trip_class_fields | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_containers | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_generic_argument | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_nested | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_optional_slot_and_optional_tuple | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_pair | y | y | y | - | python_pydantic2, typescript_node, rust | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_pair_async | y | y | y | - | python_pydantic2, typescript_node, rust | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_single_and_repeated | y | y | y | - | python_pydantic2, typescript_node, rust | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_union_arms | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_round_trip_wide | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_thrown_unnamed_tuple | - | - | - | y | go | only Go and Java need a fallback for a tuple with no generated type |
| type_shapes/tuples_thrown_value | y | y | y | y | all | C# covers tuples in its own tuples fixture |
| type_shapes/tuples_wrong_arity_and_slots_rejected | y | y | - | - | python_pydantic2, typescript_node | C# covers tuples in its own tuples fixture |
| type_shapes/type_alias_declared_before_classes_is_importable | y | - | - | - | python_pydantic2 | validates Python-specific generated type alias ordering |
| type_shapes/union_aliases_are_transparent_and_flatten_before_thresholding | - | - | - | y | all |  |
| type_shapes/unions_round_trip_bool_literals | - | - | y | - | rust | the go_codegen union edges are exercised by the Go and Rust SDKs |
| type_shapes/unions_round_trip_dedup | y | y | y | - | all |  |
| type_shapes/unions_round_trip_int_literals | - | - | y | - | rust | the go_codegen union edges are exercised by the Go and Rust SDKs |
| type_shapes/unions_round_trip_null_to_end | y | y | y | - | all |  |
| type_shapes/unions_round_trip_optional_plus_null | y | y | y | - | all |  |
| type_shapes/unions_round_trip_overlapping_lists | - | - | y | - | rust | the go_codegen union edges are exercised by the Go and Rust SDKs |
| type_shapes/unions_round_trip_singleton_unwrap | y | y | y | - | all |  |
| type_shapes/unions_round_trip_str_or_int_list | y | - | y | - | all |  |
| type_shapes/unions_round_trip_t | y | y | y | - | all |  |
| type_shapes/unions_round_trip_union_container | y | y | y | - | all |  |
| type_shapes/void_no_op | y | y | y | - | all |  |
| unsupported_only/compile_unsupported_only_package_compiles | - | - | - | y | all |  |

## Baseline comparison

### Resolved baseline gaps

- `function_calls/host_callables_rejects_callable_args_on_the_generated_sync_path_instead_of_hanging` in `go`
- `function_calls/host_callables_rejects_callable_args_on_the_generated_sync_path_instead_of_hanging` in `python_pydantic2`
- `function_calls/host_callables_rejects_callable_args_on_the_generated_sync_path_instead_of_hanging` in `rust`

