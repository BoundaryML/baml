//! Pass 2d: Emit workspace `Cargo.toml` and non-destructive `crates/<crate>/`
//! scaffolds where every function body panics with `todo!("implement ...")`.

use std::collections::BTreeMap;

use proc_macro2::TokenStream;
use quote::quote;

use crate::{
    emit_bindings::compute_root_claimed,
    ident::{format_rust, rust_ident},
    plan::{CratePlan, RustWorkspacePlan, TraitOwner, TypePath},
    ty_render::{RenderStyle, RustClassRender, render_trait_method_signature},
};

#[derive(Default)]
struct RustClassTree<'a> {
    submodules: BTreeMap<String, RustClassTree<'a>>,
    classes: Vec<&'a str>,
}

impl<'a> RustClassTree<'a> {
    fn insert(&mut self, modules: &'a [String], name: &'a str) {
        if let Some((first, rest)) = modules.split_first() {
            self.submodules
                .entry(first.clone())
                .or_default()
                .insert(rest, name);
        } else {
            self.classes.push(name);
        }
    }

    fn render(&self) -> TokenStream {
        let mut items = Vec::new();
        for cls in &self.classes {
            let ident = rust_ident(cls);
            items.push(quote! { pub struct #ident; });
        }
        for (sub_name, sub_tree) in &self.submodules {
            let sub_ident = rust_ident(sub_name);
            let sub_body = sub_tree.render();
            items.push(quote! {
                pub mod #sub_ident {
                    #sub_body
                }
            });
        }
        quote! { #(#items)* }
    }
}

/// Emit root `baml_native/Cargo.toml` (always a workspace).
pub(crate) fn emit_workspace_cargo_toml(_plan: &RustWorkspacePlan) -> String {
    "[workspace]\n\
     resolver = \"2\"\n\
     members = [\"crates/*\", \"generated/*\"]\n"
        .to_string()
}

/// Emit `baml_native/crates/<crate>/Cargo.toml`.
pub(crate) fn emit_scaffold_cargo_toml(crate_plan: &CratePlan) -> String {
    format!(
        "[package]\n\
         name = \"{}\"\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         \n\
         [dependencies]\n\
         baml_bindings = {{ package = \"{}\", path = \"../../generated/bindings_{}\" }}\n",
        crate_plan.user_pkg_name, crate_plan.bindings_pkg_name, crate_plan.crate_name
    )
}

/// Emit `baml_native/crates/<crate>/src/lib.rs` with panicking `todo!()` stubs.
pub(crate) fn emit_scaffold_lib_rs(plan: &RustWorkspacePlan, crate_plan: &CratePlan) -> String {
    emit_scaffold_lib_rs_with_roots(plan, crate_plan, &quote! { ::baml_bindings }, false)
}

/// Emit a scaffold `src/lib.rs` with explicit `bindings_root` (e.g.
/// `crate::bindings`) and optional inline `pub mod bindings; mod glue;`.
pub(crate) fn emit_scaffold_lib_rs_with_roots(
    plan: &RustWorkspacePlan,
    crate_plan: &CratePlan,
    bindings_root: &TokenStream,
    include_mod_decls: bool,
) -> String {
    let shadowed = compute_root_claimed(plan, crate_plan);
    let style = RenderStyle {
        is_stdlib: plan.is_stdlib,
        shadowed: &shadowed,
    };

    let natives_ident = rust_ident(if plan.is_stdlib {
        "Natives"
    } else {
        "Functions"
    });
    let ns_trait_ident = rust_ident(if plan.is_stdlib { "Rust" } else { "Functions" });
    let cls_trait_ident = rust_ident(if plan.is_stdlib { "Rust" } else { "Methods" });

    let natives_struct = crate_plan
        .needs_natives_struct
        .then(|| quote! { pub struct #natives_ident; });

    let mut class_tree = RustClassTree::default();
    for path in &crate_plan.rust_classes {
        class_tree.insert(&path.modules, &path.name);
    }
    let class_defs = class_tree.render();

    let crate_user_root = quote! { crate };
    let mut impl_blocks = Vec::new();
    for tp in &crate_plan.traits {
        let (target_ty, trait_path, err_prefix) = match &tp.owner {
            TraitOwner::Namespace(ns) => {
                let mods = ns.iter().map(|m| rust_ident(m));
                let mods2 = ns.iter().map(|m| rust_ident(m));
                (
                    quote! { #natives_ident },
                    quote! { #bindings_root #(::#mods)* ::#ns_trait_ident },
                    quote! { #bindings_root #(::#mods2)* },
                )
            }
            TraitOwner::Class {
                path,
                is_rust_class,
            } => {
                let mods = path.modules.iter().map(|m| rust_ident(m));
                let mods2 = path.modules.iter().map(|m| rust_ident(m));
                let cls_ident = rust_ident(&path.name);
                let target = if *is_rust_class {
                    render_local_class_path(path)
                } else {
                    quote! { #natives_ident }
                };
                (
                    target,
                    quote! { #bindings_root #(::#mods)* ::#cls_ident::#cls_trait_ident },
                    quote! { #bindings_root #(::#mods2)* ::#cls_ident },
                )
            }
        };

        let assoc_impls: Vec<TokenStream> = if include_mod_decls {
            Vec::new()
        } else {
            tp.same_crate_rust_classes
                .iter()
                .map(|(cls_path, assoc_name)| {
                    let assoc_ident = rust_ident(assoc_name);
                    let local_cls = render_local_class_path(cls_path);
                    quote! { type #assoc_ident = #local_cls; }
                })
                .collect()
        };

        let methods = tp.methods.iter().map(|func| {
            let sig = render_trait_method_signature(
                bindings_root,
                style,
                RustClassRender::DirectCrate(&crate_user_root),
                Some(&err_prefix),
                func,
                true,
            );
            let msg = format!("implement {}", func.display_path);
            quote! {
                #sig {
                    todo!(#msg)
                }
            }
        });

        impl_blocks.push(quote! {
            #[allow(unused_variables)]
            impl #trait_path for #target_ty {
                #(#assoc_impls)*
                #(#methods)*
            }
        });
    }

    let mod_decls = include_mod_decls.then(|| {
        quote! {
            pub mod bindings;
            mod glue;
        }
    });

    let tokens = quote! {
        #![allow(non_snake_case, non_camel_case_types)]

        #mod_decls
        #natives_struct
        #class_defs
        #(#impl_blocks)*
    };

    format_rust(&tokens)
}

fn render_local_class_path(path: &TypePath) -> TokenStream {
    let mods = path.modules.iter().map(|m| rust_ident(m));
    let name = rust_ident(&path.name);
    if path.modules.is_empty() {
        quote! { #name }
    } else {
        quote! { crate #(::#mods)* ::#name }
    }
}
