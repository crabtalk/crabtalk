//! `#[tool]` — turns a function into a tool of a loadable service.
//!
//! `#[tool]`, `#[derive(Schema)]`, `#[event]` and `#[error_code]` go on items
//! anywhere in the service's crate.

use proc_macro::TokenStream;
use syn::{DeriveInput, Expr, ExprLit, ItemFn, Lit, parse_macro_input};

mod declaration;
mod declare;
mod record;
mod schema;
mod syscalls;
mod tool;

/// Each line of a doc comment, trimmed.
fn doc_lines(attrs: &[syn::Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter_map(|attribute| {
            if attribute.path().is_ident("doc")
                && let syn::Meta::NameValue(pair) = &attribute.meta
                && let Expr::Lit(ExprLit {
                    lit: Lit::Str(line),
                    ..
                }) = &pair.value
            {
                Some(line.value().trim().to_owned())
            } else {
                None
            }
        })
        .collect()
}

/// A doc comment, joined into one line.
fn docs(attrs: &[syn::Attribute]) -> String {
    doc_lines(attrs).join(" ").trim().to_owned()
}

/// A `snake_case` name as `PascalCase`.
fn pascal(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = true;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Declare the syscalls a service may call, emitting a stub for each.
///
/// ```ignore
/// berm_lang::syscalls! {
///     namespace = "berm";
///     mod fs {
///         /// Read a file whole.
///         fn read(path: &str) -> Vec<u8>;
///     }
/// }
/// ```
///
/// [`hosts!`] takes the same declaration and emits what a host registers under.
/// Each side writes it in its own crate, and drift is caught on the first call:
/// a renamed call is an import nothing is registered for, refused at deploy.
#[proc_macro]
pub fn syscalls(input: TokenStream) -> TokenStream {
    parse_macro_input!(input as syscalls::Declaration)
        .expand(syscalls::Side::Guest)
        .into()
}

/// Typed calls, types and events for another service, from its IDL.
///
/// ```ignore
/// berm_lang::declare_service!(hn);
///
/// let lanes = hn::calls::lanes()?;
/// ```
///
/// Reads `idls/hn.json`, the IDL of the service deployed as `hn`, from the crate's
/// directory or the nearest ancestor that has one. A call takes the tool's
/// arguments in the IDL's key order, an optional one as an `Option`.
#[proc_macro]
pub fn declare_service(input: TokenStream) -> TokenStream {
    let name = parse_macro_input!(input as syn::Ident);
    declare::expand(&name)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The other side of [`syscalls!`]: one constructor per name, taking the
/// implementation and returning the `Syscall` that serves it.
#[proc_macro]
pub fn hosts(input: TokenStream) -> TokenStream {
    parse_macro_input!(input as syscalls::Declaration)
        .expand(syscalls::Side::Host)
        .into()
}

/// Make a function a tool of the service its crate builds.
///
/// ```ignore
/// use berm_lang::{Result, tool};
///
/// /// Greets `name`.
/// #[tool(access = "public")]
/// pub fn greet(
///     /// Who to greet.
///     name: String,
/// ) -> Result<String> {
///     Ok(format!("hello, {name}"))
/// }
/// ```
///
/// Its doc comment is the description the model reads. Its parameters are the
/// properties of its arguments, each a `Schema` type, and a parameter's doc
/// comment is its description. It returns `berm_lang::Result<T>`: `T` is its
/// reply, written as JSON, and `()` replies nothing. Metadata is declared on
/// `#[tool]`; a tool without `access` is private to the account running the
/// service. The first doc line is its title and the remaining lines are its
/// description. `query` marks a tool read-only; `cron` and `webhook` identify
/// tools the host alone runs.
/// `ui = "inbox"` names the MCP App page its calls open, `inbox.html` among
/// the service's built pages; only a tool that takes calls names one.
///
/// `request` marks a read-only review builder for a host's service-request flow.
/// Its implementation returns `berm_lang::abi::requests::Review<T>`; a supporting
/// host returns a review link to the outside caller.
#[proc_macro_attribute]
pub fn tool(args: TokenStream, item: TokenStream) -> TokenStream {
    let mut options = tool::Options::default();
    let parser = syn::meta::parser(|meta| options.parse(meta));
    parse_macro_input!(args with parser);
    let function = parse_macro_input!(item as ItemFn);
    tool::expand(options, function)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A type's JSON Schema, and the serde impls that read and write it.
///
/// A struct with named fields is an object titled by its name: a field's doc
/// comment is its description, and an `Option` field may be absent. An enum
/// of unit variants is a string, each variant in `snake_case`.
/// Payload variants use serde's external tag with a named object or one field.
#[proc_macro_derive(Schema)]
pub fn derive_schema(input: TokenStream) -> TokenStream {
    schema::derive(&parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A typed log, emitted with `berm_lang::emit!` under the struct's name and
/// listed in the service's manifest. Its doc comment is what a reader of the
/// logs is told it means; `#[deprecated]` marks it so in the manifest.
#[proc_macro_attribute]
pub fn event(args: TokenStream, item: TokenStream) -> TokenStream {
    let _ = parse_macro_input!(args as syn::parse::Nothing);
    schema::event(parse_macro_input!(item as syn::ItemStruct))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// An enum of a service's failures. Each variant takes `#[msg("…")]`, the
/// message a tool failing with it answers, and converts into
/// `berm_lang::Error`.
#[proc_macro_attribute]
pub fn error_code(args: TokenStream, item: TokenStream) -> TokenStream {
    let _ = parse_macro_input!(args as syn::parse::Nothing);
    schema::error_code(parse_macro_input!(item as syn::ItemEnum))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
