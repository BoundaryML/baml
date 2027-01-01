//! Checks the C functions that the crates linked into Rust packages import from
//! `bex2_runtime` and `bex2_scheduler`. Those crates cannot depend on the
//! runtime, so they declare what they call, and the linker compares only names.
//!
//! Also checks that the symbol which keeps objects built for different ABIs from
//! linking changes with the ABI.

#![cfg(not(target_family = "wasm"))]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{
    Abi, Attribute, FnArg, ForeignItem, GenericArgument, ItemForeignMod, ItemStruct, ItemType,
    PathArguments, ReturnType, Signature, Type, visit::Visit,
};

/// The C functions and the types that one file declares.
#[derive(Default)]
struct Declarations {
    imports: Vec<Signature>,
    exports: Vec<Signature>,
    aliases: BTreeMap<String, Type>,
    structs: BTreeMap<String, ItemStruct>,
}

fn is_runtime_symbol(signature: &Signature) -> bool {
    let name = signature.ident.to_string();
    name.starts_with("baml_rt_") || name.starts_with("baml_native_rt_")
}

fn is_c(abi: Option<&Abi>) -> bool {
    abi.and_then(|abi| abi.name.as_ref())
        .is_some_and(|name| name.value() == "C")
}

impl<'ast> Visit<'ast> for Declarations {
    fn visit_item_foreign_mod(&mut self, block: &'ast ItemForeignMod) {
        for item in &block.items {
            if let ForeignItem::Fn(function) = item
                && is_runtime_symbol(&function.sig)
            {
                self.imports.push(function.sig.clone());
            }
        }
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let exported = function
            .attrs
            .iter()
            .any(|attr| attr.to_token_stream().to_string().contains("no_mangle"));
        if exported && is_c(function.sig.abi.as_ref()) && is_runtime_symbol(&function.sig) {
            self.exports.push(function.sig.clone());
        }
        syn::visit::visit_item_fn(self, function);
    }

    fn visit_item_type(&mut self, alias: &'ast ItemType) {
        self.aliases
            .insert(alias.ident.to_string(), (*alias.ty).clone());
    }

    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        self.structs.insert(item.ident.to_string(), item.clone());
    }
}

impl Declarations {
    /// `ty` as C sees it: a pointer to an opaque type is `*?`, and names that
    /// stand for the same type in different crates are the same.
    fn c_type(&self, ty: &Type) -> String {
        match ty {
            Type::Ptr(pointer) => match self.c_type(&pointer.elem).as_str() {
                "c_void" => "*?".to_owned(),
                pointee => format!("*{pointee}"),
            },
            Type::BareFn(function) => {
                assert!(
                    is_c(function.abi.as_ref()),
                    "a callback must be a C function"
                );
                let args = function.inputs.iter().map(|arg| self.c_type(&arg.ty));
                self.c_function(args, &function.output)
            }
            Type::Path(path) => {
                let segment = path.path.segments.last().unwrap();
                let name = segment.ident.to_string();
                if name == "Option"
                    && let PathArguments::AngleBracketed(args) = &segment.arguments
                    && let Some(GenericArgument::Type(ty)) = args.args.first()
                {
                    // Null stands for `None`, which the other side has to know.
                    return format!("nullable {}", self.c_type(ty));
                }
                if let Some(ty) = self.aliases.get(&name) {
                    return self.c_type(ty);
                }
                match name.as_str() {
                    "BamlCtx" => "OSWorker".to_owned(),
                    "RawVal" => "Value".to_owned(),
                    _ => name,
                }
            }
            _ => ty.to_token_stream().to_string(),
        }
    }

    fn c_function(&self, args: impl Iterator<Item = String>, output: &ReturnType) -> String {
        let args = args.collect::<Vec<_>>().join(", ");
        match output {
            ReturnType::Default => format!("fn({args})"),
            ReturnType::Type(_, ty) => format!("fn({args}) -> {}", self.c_type(ty)),
        }
    }

    fn c_signature(&self, signature: &Signature) -> String {
        let args = signature.inputs.iter().map(|arg| match arg {
            FnArg::Typed(arg) => self.c_type(&arg.ty),
            FnArg::Receiver(_) => unreachable!("a C function has no receiver"),
        });
        self.c_function(args, &signature.output)
    }

    fn c_fields(&self, item: &ItemStruct) -> Vec<(String, String)> {
        let field = |field: &syn::Field| {
            let name = field.ident.as_ref().unwrap().to_string();
            (name, self.c_type(&field.ty))
        };
        item.fields.iter().map(field).collect()
    }
}

/// Whether two results of [`Declarations::c_type`] or
/// [`Declarations::c_signature`] agree, where `*?` matches any pointer.
fn agree(a: &str, b: &str) -> bool {
    fn tokens(ty: &str) -> Vec<&str> {
        ty.split_inclusive([',', '(', ')', ' '])
            .flat_map(|part| {
                let word = part.trim_end_matches([',', '(', ')', ' ']);
                [word, part[word.len()..].trim()]
            })
            .filter(|token| !token.is_empty())
            .collect()
    }
    let (a, b) = (tokens(a), tokens(b));
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            *a == b || (*a == "*?" && b.starts_with('*')) || (b == "*?" && a.starts_with('*'))
        })
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

/// The declarations in each file of `crates/*/src` that has C functions.
fn declarations() -> Vec<(PathBuf, Declarations)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(crates_dir()).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    let mut files: Vec<(PathBuf, Declarations)> = files
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).unwrap();
            if !source.contains("extern \"C\"") || !source.contains("baml_") {
                return None;
            }
            let file = syn::parse_file(&source)
                .unwrap_or_else(|err| panic!("cannot parse {}: {err}", path.display()));
            let mut declarations = Declarations::default();
            declarations.visit_file(&file);
            Some((path, declarations))
        })
        .collect();

    // A file may name an alias from another one.
    let mut aliases = BTreeMap::new();
    for (_, file) in &files {
        aliases.extend(file.aliases.clone());
    }
    for (_, file) in &mut files {
        for (name, ty) in &aliases {
            file.aliases
                .entry(name.clone())
                .or_insert_with(|| ty.clone());
        }
    }
    files
}

#[test]
fn imported_c_functions_match_their_definitions() {
    let files = declarations();
    let mut exports: BTreeMap<String, Vec<(&Path, String)>> = BTreeMap::new();
    for (path, file) in &files {
        for signature in &file.exports {
            exports
                .entry(signature.ident.to_string())
                .or_default()
                .push((path, file.c_signature(signature)));
        }
    }

    let mut errors = Vec::new();
    let mut imported = BTreeSet::new();
    for (path, file) in &files {
        for signature in &file.imports {
            let name = signature.ident.to_string();
            let import = file.c_signature(signature);
            let Some(definitions) = exports.get(&name) else {
                errors.push(format!("{}: {name} is not defined", path.display()));
                continue;
            };
            for (definition_path, definition) in definitions {
                if !agree(&import, definition) {
                    errors.push(format!(
                        "{name}\n  {}: {import}\n  {}: {definition}",
                        path.display(),
                        definition_path.display()
                    ));
                }
            }
            imported.insert(name);
        }
    }
    assert!(imported.len() > 100, "found only {imported:?}");

    // Compiled code calls these two, and nothing else may be left uncalled.
    imported.extend(["baml_native_rt_async_poll", "baml_native_rt_async_drop"].map(String::from));
    for name in exports.keys() {
        if name.starts_with("baml_native_rt_") && !imported.contains(name) {
            errors.push(format!("{name} is exported, and nothing imports it"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn structs_shared_by_copy_match() {
    let files = declarations();
    let copies: Vec<_> = files
        .iter()
        .filter_map(|(path, file)| Some((path, file.c_fields(file.structs.get("IoPollerOps")?))))
        .collect();
    let [(_, first), (_, second)] = copies.as_slice() else {
        panic!("`IoPollerOps` is in `bex2_scheduler` and `bex2_netpoll`: {copies:?}");
    };
    assert_eq!(first.len(), second.len());
    for ((name, ty), (other_name, other_ty)) in first.iter().zip(second) {
        assert_eq!(name, other_name);
        assert!(agree(ty, other_ty), "{name}: {ty} and {other_ty}");
    }
}

#[test]
fn signatures_that_differ_do_not_agree() {
    let signature = |source: &str| {
        Declarations::default().c_signature(&syn::parse_str::<Signature>(source).unwrap())
    };
    let import = signature("fn f(worker: *mut c_void, len: usize, out: *mut RawVal) -> u8");
    for (definition, expected) in [
        (
            "fn f(w: *mut OSWorker, n: usize, out: *mut Value) -> u8",
            true,
        ),
        (
            "fn f(w: *mut OSWorker, n: usize, out: *mut Value) -> bool",
            false,
        ),
        ("fn f(w: *mut OSWorker, n: usize, out: *mut Value)", false),
        (
            "fn f(w: *mut OSWorker, n: u32, out: *mut Value) -> u8",
            false,
        ),
        (
            "fn f(w: *mut OSWorker, n: usize, out: *mut u8) -> u8",
            false,
        ),
        (
            "fn f(w: *mut OSWorker, out: *mut Value, n: usize) -> u8",
            false,
        ),
        ("fn f(w: *mut OSWorker, n: usize) -> u8", false),
    ] {
        assert_eq!(
            agree(&import, &signature(definition)),
            expected,
            "{definition}"
        );
    }
}

/// The items that decide how compiled programs, Rust packages and the runtime
/// lay out what they share: types, constants, and the macros that define them.
struct AbiItems {
    /// Whether only the types of serialized metadata count.
    only_serialized: bool,
    items: BTreeSet<String>,
}

impl AbiItems {
    fn add(&mut self, attrs: &[Attribute], item: &impl ToTokens) {
        let serialized = attrs.iter().any(|attr| {
            attr.path().is_ident("derive")
                && attr
                    .to_token_stream()
                    .to_string()
                    .contains("BorshSerialize")
        });
        if serialized || !self.only_serialized {
            let mut text = String::new();
            write_tokens(item.to_token_stream(), &mut text);
            self.items.insert(text);
        }
    }
}

impl<'ast> Visit<'ast> for AbiItems {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let is_test = |attr: &Attribute| attr.to_token_stream().to_string().contains("test");
        if !module.attrs.iter().any(is_test) {
            syn::visit::visit_item_mod(self, module);
        }
    }

    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}

    fn visit_impl_item_fn(&mut self, _: &'ast syn::ImplItemFn) {}

    fn visit_item_struct(&mut self, item: &'ast ItemStruct) {
        self.add(&item.attrs, item);
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        self.add(&item.attrs, item);
    }

    fn visit_item_union(&mut self, item: &'ast syn::ItemUnion) {
        self.add(&item.attrs, item);
    }

    fn visit_item_type(&mut self, item: &'ast ItemType) {
        self.add(&item.attrs, item);
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        // `const _` holds assertions.
        if item.ident != "_" {
            self.add(&item.attrs, item);
        }
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        self.add(&item.attrs, item);
    }

    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        if item
            .ident
            .as_ref()
            .is_none_or(|name| name != "native_abi_symbol")
        {
            self.add(&item.attrs, item);
        }
    }
}

/// Writes `tokens` without what does not change the ABI: comments, lints and
/// visibility.
fn write_tokens(tokens: TokenStream, out: &mut String) {
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match &token {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                if let Some(TokenTree::Group(group)) = tokens.peek()
                    && let Some(TokenTree::Ident(name)) = group.stream().into_iter().next()
                    && ["doc", "allow", "expect", "must_use", "inline"]
                        .iter()
                        .any(|skip| name == skip)
                {
                    tokens.next();
                    continue;
                }
            }
            TokenTree::Ident(ident) if ident == "pub" => {
                if let Some(TokenTree::Group(group)) = tokens.peek()
                    && let Some(TokenTree::Ident(scope)) = group.stream().into_iter().next()
                    && ["crate", "super", "self", "in"]
                        .iter()
                        .any(|word| scope == word)
                {
                    tokens.next();
                }
                continue;
            }
            _ => {}
        }
        if let TokenTree::Group(group) = &token {
            let (open, close) = match group.delimiter() {
                Delimiter::Parenthesis => ("( ", ") "),
                Delimiter::Brace => ("{ ", "} "),
                Delimiter::Bracket => ("[ ", "] "),
                Delimiter::None => ("", ""),
            };
            out.push_str(open);
            write_tokens(group.stream(), out);
            out.push_str(close);
        } else {
            out.push_str(&token.to_string());
            out.push(' ');
        }
    }
}

/// Change this when the ABI changes in a way that its declarations do not show,
/// such as what a runtime function does with an argument.
const ABI_REVISION: u32 = 0;

#[test]
fn the_abi_symbol_has_the_hash_of_the_abi() {
    let mut abi = AbiItems {
        only_serialized: false,
        items: BTreeSet::new(),
    };
    for (name, only_serialized) in [
        ("bex2_abi", false),
        ("bex2_heap_types", false),
        // The metadata of a program holds its types.
        ("baml_type", true),
    ] {
        abi.only_serialized = only_serialized;
        let mut files = Vec::new();
        rust_files(&crates_dir().join(name).join("src"), &mut files);
        for path in files {
            let source = fs::read_to_string(&path).unwrap();
            abi.visit_file(&syn::parse_file(&source).unwrap());
        }
    }
    for (_, file) in declarations() {
        for import in &file.imports {
            abi.items
                .insert(format!("{} {}", import.ident, file.c_signature(import)));
        }
    }
    assert!(
        abi.items.len() > 500,
        "found only {} items",
        abi.items.len()
    );

    // FNV-1a, which is the same everywhere.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for item in [ABI_REVISION.to_string()].iter().chain(&abi.items) {
        for byte in item.bytes().chain([0]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(
        bex2_heap_types::native_abi_symbol!(),
        format!("baml_abi_{hash:016x}"),
        "the native ABI changed: put the name on the right in `native_abi_symbol!`"
    );
}

#[test]
fn comments_and_visibility_are_not_in_the_hash_of_the_abi() {
    let text = |source: &str| {
        let mut out = String::new();
        write_tokens(source.parse().unwrap(), &mut out);
        out
    };
    let plain = text("#[repr(C)] struct Header { tag: u8, len: u32 }");
    assert_eq!(
        plain,
        text(
            "/// Doc.\n#[repr(C)] #[allow(unused)] pub struct Header { /** The tag. */ pub(crate) tag: u8, pub len: u32 }"
        )
    );
    for changed in [
        "#[repr(C)] struct Header { len: u32, tag: u8 }",
        "#[repr(C)] struct Header { tag: u8, len: u64 }",
        "struct Header { tag: u8, len: u32 }",
    ] {
        assert_ne!(plain, text(changed));
    }
}
