use proc_macro::TokenStream;

/// The fallback app marks what its web view may call. Here such a function is only a function.
#[proc_macro_attribute]
pub fn command(_: TokenStream, item: TokenStream) -> TokenStream {
    item
}
