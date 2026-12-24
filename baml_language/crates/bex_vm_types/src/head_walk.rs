//! Every [`TypeHead`] an [`Object`] reaches.
//!
//! A head is a pointer into the heap, so the collector must trace and repoint it
//! exactly like any other reference. The walk *within* a type is generated
//! (`visit_heads`/`visit_heads_mut`), so a new head-bearing position in the type
//! family is covered automatically. The list of type-carrying **object fields**
//! below is not: adding one means adding it here, and the loader's closing
//! assertion is what catches a miss.
//!
//! Three callers share this: the loader binds each head to the declaration it
//! names, the collector traces heads as live edges, and it repoints them when a
//! declaration moves. All three need *every* head, so the shared and mutable
//! forms are expanded from one macro rather than written twice — a body that
//! could drift is a body that will.
//!
//! `Object::Future` walks through [`crate::types::Future::visit_heads`]: its
//! output types live behind accessors, but their heads are ordinary heap
//! edges — the future's *root* walk only repoints the future object itself,
//! so liveness and repointing of the output-type declarations happen here.

use crate::{Function, Object, TypeHead};

macro_rules! walk_function_heads {
    ($name:ident, $visit:ident $(, $mut:tt)?) => {
        /// Call `f` on every head a function reaches: its signature, its
        /// bounds, and the type templates in its constant pool.
        pub fn $name(func: &$($mut)? Function, f: &mut impl FnMut(&$($mut)? TypeHead)) {
            func.return_type.$visit(f);
            func.throws_type.$visit(f);
            for param in &$($mut)? func.param_types {
                param.$visit(f);
            }
            for bounds in &$($mut)? func.generic_param_bounds {
                for bound in bounds {
                    f(&$($mut)? bound.interface);
                    for arg in &$($mut)? bound.args {
                        arg.$visit(f);
                    }
                    for (_, assoc) in &$($mut)? bound.assoc {
                        assoc.$visit(f);
                    }
                }
            }
            for constant in &$($mut)? func.bytecode.constants {
                match constant {
                    crate::ConstValue::Type(template) => template.$visit(f),
                    crate::ConstValue::ClassWithTypeArgs {
                        type_args_templates,
                        ..
                    } => {
                        for template in type_args_templates {
                            template.$visit(f);
                        }
                    }
                    _ => {}
                }
            }
        }
    };
}

walk_function_heads!(visit_function_heads, visit_heads);
walk_function_heads!(visit_function_heads_mut, visit_heads_mut, mut);

macro_rules! walk_object_heads {
    ($name:ident, $visit:ident, $func_walk:ident $(, $mut:tt)?) => {
        /// Call `f` on every head `object` reaches.
        pub fn $name(object: &$($mut)? Object, f: &mut impl FnMut(&$($mut)? TypeHead)) {
            match object {
                Object::Class(class) => {
                    for tag in &$($mut)? class.tags {
                        f(&$($mut)? tag.tag_class);
                    }
                    match &$($mut)? class.body {
                        crate::ClassBody::Fields(fields) => {
                            for field in fields {
                                field.field_type.$visit(f);
                                field.field_template.$visit(f);
                                if let Some(exact) = &$($mut)? field.runtime_type {
                                    exact.ty.$visit(f);
                                }
                                for tag in &$($mut)? field.tags {
                                    f(&$($mut)? tag.tag_class);
                                }
                            }
                        }
                        // A kind names no type.
                        crate::ClassBody::RustType(_) => {}
                    }
                }
                Object::Enum(enm) => {
                    for tag in &$($mut)? enm.tags {
                        f(&$($mut)? tag.tag_class);
                    }
                    for variant in &$($mut)? enm.variants {
                        for tag in &$($mut)? variant.tags {
                            f(&$($mut)? tag.tag_class);
                        }
                    }
                }
                Object::Interface(iface) => {
                    for (_, bounds) in &$($mut)? iface.args {
                        for bound in bounds {
                            bound.$visit(f);
                        }
                    }
                    for req in &$($mut)? iface.requires {
                        req.$visit(f);
                    }
                    for (_, assoc) in &$($mut)? iface.assoc {
                        assoc.$visit(f);
                    }
                    for field in &$($mut)? iface.fields {
                        field.ty.$visit(f);
                    }
                    for method in &$($mut)? iface.methods {
                        for arg in &$($mut)? method.args {
                            arg.$visit(f);
                        }
                        for (_, kwarg) in &$($mut)? method.kwargs {
                            kwarg.$visit(f);
                        }
                        method.returns.$visit(f);
                        method.errors.$visit(f);
                    }
                }
                Object::ImplRule(rule) => {
                    rule.for_ty_pattern.$visit(f);
                    for bounds in &$($mut)? rule.generic_param_bounds {
                        for bound in bounds {
                            f(&$($mut)? bound.interface);
                            for arg in &$($mut)? bound.args {
                                arg.$visit(f);
                            }
                            for (_, assoc) in &$($mut)? bound.assoc {
                                assoc.$visit(f);
                            }
                        }
                    }
                    for arg in &$($mut)? rule.interface_args {
                        arg.$visit(f);
                    }
                    for (_, assoc) in &$($mut)? rule.interface_assoc {
                        assoc.$visit(f);
                    }
                    for (_, method) in &$($mut)? rule.methods {
                        for frame in &$($mut)? method.frame {
                            frame.$visit(f);
                        }
                    }
                }
                Object::Function(func) => $func_walk(func, f),
                Object::TypeAlias(alias) => alias.definition.$visit(f),
                Object::Type(value) => value.ty.$visit(f),
                // A payload's element type, where it has one, is the
                // instance's type argument; an interface witness also holds
                // the type it is witnessed at.
                Object::RustInstance(instance) => {
                    for arg in &$($mut)? *instance.class_type_args {
                        arg.$visit(f);
                    }
                    match &$($mut)? instance.payload {
                        crate::RustPayload::InterfaceWitness(witness) => {
                            witness.interface_ty.$visit(f);
                        }
                        crate::RustPayload::Foreign(_)
                        | crate::RustPayload::DefaultHasher(_)
                        | crate::RustPayload::Sha256(_)
                        | crate::RustPayload::Aes256GcmSiv(_)
                        | crate::RustPayload::Aes128GcmSiv(_)
                        | crate::RustPayload::ChaCha20Poly1305(_)
                        | crate::RustPayload::XChaCha20Poly1305(_)
                        | crate::RustPayload::Regex(_)
                        | crate::RustPayload::CsvRecord(_)
                        | crate::RustPayload::Semaphore(_)
                        | crate::RustPayload::Permit(_)
                        | crate::RustPayload::Ticket(_)
                        | crate::RustPayload::CancelToken(_)
                        | crate::RustPayload::SpanId(_)
                        | crate::RustPayload::TraceOptions(_)
                        | crate::RustPayload::ReservedSpan(_)
                        | crate::RustPayload::File(_)
                        | crate::RustPayload::Glob(_)
                        | crate::RustPayload::OutputFormat(_)
                        | crate::RustPayload::Lock(_)
                        | crate::RustPayload::TcpStream(_)
                        | crate::RustPayload::TcpListener(_)
                        | crate::RustPayload::UdpSocket(_)
                        | crate::RustPayload::Xoshiro256PlusPlus(_)
                        | crate::RustPayload::ChaCha20(_)
                        | crate::RustPayload::CsvReader(_)
                        | crate::RustPayload::CsvWriter(_)
                        | crate::RustPayload::ClassBuilder(_)
                        | crate::RustPayload::ChildProcess(_)
                        | crate::RustPayload::ReadPipe(_)
                        | crate::RustPayload::WritePipe(_)
                        | crate::RustPayload::WebSocket(_)
                        | crate::RustPayload::HttpBody(_)
                        | crate::RustPayload::SseStream(_)
                        | crate::RustPayload::HttpServer(_)
                        | crate::RustPayload::TlsKeys(_)
                        | crate::RustPayload::HostValue(_)
                        | crate::RustPayload::Prompt(_) => {}
                    }
                }
                Object::Closure(closure) => {
                    for arg in &$($mut)? *closure.captured_type_args {
                        arg.$visit(f);
                    }
                }
                Object::BoundMethod(bm) => {
                    for arg in &$($mut)? *bm.type_args {
                        arg.$visit(f);
                    }
                }
                Object::GenericFunction(gf) => {
                    for arg in &$($mut)? *gf.type_args {
                        arg.$visit(f);
                    }
                }
                Object::HostClosure(hc) => {
                    hc.ret_ty.$visit(f);
                    hc.throws_ty.$visit(f);
                    for param in &$($mut)? **hc.params {
                        param.ty.$visit(f);
                    }
                }
                Object::Future(fut) => fut.$visit(f),
                Object::Array(array) => array.element_ty.$visit(f),
                Object::Map(map) => {
                    map.key_ty.$visit(f);
                    map.value_ty.$visit(f);
                }
                Object::Tuple(tuple) => {
                    for ty in &$($mut)? *tuple.element_tys {
                        ty.$visit(f);
                    }
                }
                // Carry no head. `Package` references declarations by pointer,
                // and the rest are plain values.
                Object::Package(_)
                | Object::Variant(_)
                | Object::Cell(_)
                | Object::String(_)
                | Object::Bigint(_)
                | Object::Uint8Array(_)
                | Object::Tombstone
                | Object::Instance
                | Object::Float(_)
                | Object::Int(_) => {}
                #[cfg(feature = "heap_debug")]
                Object::Sentinel(_) => {}
            }
        }
    };
}

walk_object_heads!(visit_object_heads, visit_heads, visit_function_heads);
walk_object_heads!(
    visit_object_heads_mut,
    visit_heads_mut,
    visit_function_heads_mut,
    mut
);
