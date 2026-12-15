use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::{ToTokens, quote};
use sha2::{Digest, Sha256};
use syn::spanned::Spanned;

pub(crate) struct Symbol {
    pub(crate) name: String,
    pub(crate) public: bool,
    pub(crate) display: String,
    pub(crate) lines: (usize, usize),
    pub(crate) overload: Option<[u8; 32]>,
    pub(crate) signature_hash: [u8; 32],
    pub(crate) full_hash: [u8; 32],
}

impl Symbol {
    pub(crate) fn outline(&self, ranges: bool) -> String {
        let (start, end) = self.lines;
        let mut line = if ranges && end > start {
            format!("L{start}-L{end}")
        } else {
            format!("L{start}")
        };
        line.push(' ');
        let mut chars = self.display.chars();
        line.extend(chars.by_ref().take(499));
        if let Some(last) = chars.next() {
            line.push(if chars.next().is_none() { last } else { '…' });
        }
        line
    }
}

pub(crate) fn hash(bytes: impl AsRef<[u8]>) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub(crate) fn supported(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("rs" | "ts" | "tsx" | "py" | "go" | "c" | "h" | "cpp" | "hpp" | "cc" | "cxx" | "java")
    )
}

pub(crate) fn extract(path: &Path, source: &str) -> Vec<Symbol> {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => syn::parse_file(source)
            .map(|ast| rust_symbols(&ast.items))
            .unwrap_or_default(),
        Some("ts" | "tsx") => crate::typescript::symbols(source),
        Some("py") => python_symbols(source),
        Some("go") => go_symbols(source),
        Some("c" | "h" | "cpp" | "hpp" | "cc" | "cxx") => c_cpp_symbols(source),
        Some("java") => java_symbols(source),
        _ => Vec::new(),
    }
}

pub(crate) fn changes(before: Vec<Symbol>, after: Vec<Symbol>) -> Vec<String> {
    let group = |symbols: Vec<Symbol>| {
        let mut result = BTreeMap::<String, Vec<Symbol>>::new();
        for symbol in symbols {
            result.entry(symbol.name.clone()).or_default().push(symbol);
        }
        result
    };
    let mut old = group(before);
    let mut new = group(after);
    let keys = old
        .keys()
        .chain(new.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut rows = Vec::new();
    for key in keys {
        let before = old.remove(&key).unwrap_or_default();
        let mut after = new.remove(&key).unwrap_or_default();
        let overloaded = before.len() > 1 || after.len() > 1;
        for previous in before {
            let partner = if overloaded && let Some(params) = previous.overload {
                after
                    .iter()
                    .position(|symbol| symbol.overload == Some(params))
            } else {
                (!after.is_empty()).then_some(0)
            };
            let Some(index) = partner else {
                rows.push(format!(
                    "{} {key}: {}",
                    if previous.public { "! -" } else { "-" },
                    previous.display
                ));
                continue;
            };
            let current = after.remove(index);
            if previous.signature_hash != current.signature_hash {
                let prefix = if previous.public || current.public {
                    "!"
                } else {
                    "~"
                };
                rows.push(format!("{prefix} {key}: {}", current.display));
            } else if previous.full_hash != current.full_hash {
                rows.push(format!("~ {key}: {}", current.display));
            }
        }
        rows.extend(
            after
                .into_iter()
                .map(|current| format!("+ {key}: {}", current.display)),
        );
    }
    rows
}

pub(crate) fn rust_symbols(items: &[syn::Item]) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    rust_walk(items, "", &mut symbols);
    symbols
}

fn public(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
}

fn rust_symbol(
    name: String,
    public: bool,
    lines: (usize, usize),
    display: TokenStream,
    signature: TokenStream,
    full: &impl ToTokens,
) -> Symbol {
    Symbol {
        name,
        public,
        lines,
        display: display.to_string(),
        overload: None,
        signature_hash: hash(signature.to_string()),
        full_hash: hash(full.to_token_stream().to_string()),
    }
}

fn without_empty_body(tokens: TokenStream) -> TokenStream {
    let mut tokens = tokens.into_iter().collect::<Vec<_>>();
    if matches!(tokens.last(), Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Brace && group.stream().is_empty())
    {
        tokens.pop();
    }
    tokens.into_iter().collect()
}

fn rust_walk(items: &[syn::Item], prefix: &str, symbols: &mut Vec<Symbol>) {
    for item in items {
        let end = item.span().end().line;
        match item {
            syn::Item::Fn(item) => {
                let (vis, sig) = (&item.vis, &item.sig);
                let display = quote!(#vis #sig);
                symbols.push(rust_symbol(
                    format!("{prefix}{}", sig.ident),
                    public(vis),
                    (sig.fn_token.span.start().line, end),
                    display.clone(),
                    display,
                    item,
                ));
            }
            syn::Item::Mod(item) => {
                let (vis, ident) = (&item.vis, &item.ident);
                let display = quote!(#vis mod #ident);
                symbols.push(rust_symbol(
                    format!("{prefix}{ident}"),
                    public(vis),
                    (item.mod_token.span.start().line, end),
                    display.clone(),
                    display,
                    item,
                ));
                if let Some((_, items)) = &item.content {
                    rust_walk(items, &format!("{prefix}{ident}::"), symbols);
                }
            }
            syn::Item::Struct(item) => {
                let (vis, ident, generics) = (&item.vis, &item.ident, &item.generics);
                let clause = &generics.where_clause;
                let mut api = item.clone();
                api.attrs.clear();
                for field in api.fields.iter_mut() {
                    field.attrs.clear();
                    if !public(&field.vis) {
                        // Private field names and types are implementation details.
                        field.ident = field
                            .ident
                            .as_ref()
                            .map(|_| syn::Ident::new("private", proc_macro2::Span::call_site()));
                        field.ty = syn::parse_quote!(());
                    }
                }
                symbols.push(rust_symbol(
                    format!("{prefix}{ident}"),
                    public(vis),
                    (item.struct_token.span.start().line, end),
                    quote!(#vis struct #ident #generics #clause),
                    api.to_token_stream(),
                    item,
                ));
            }
            syn::Item::Enum(item) => {
                let (vis, ident, generics) = (&item.vis, &item.ident, &item.generics);
                let clause = &generics.where_clause;
                symbols.push(rust_symbol(
                    format!("{prefix}{ident}"),
                    public(vis),
                    (item.enum_token.span.start().line, end),
                    quote!(#vis enum #ident #generics #clause),
                    item.to_token_stream(),
                    item,
                ));
            }
            syn::Item::Trait(item) => {
                let owner = format!("{prefix}{}", item.ident);
                let exposed = public(&item.vis);
                let mut header = item.clone();
                header.attrs.clear();
                header.items.clear();
                let display = without_empty_body(header.to_token_stream());
                let mut api = item.clone();
                for member in &mut api.items {
                    if let syn::TraitItem::Fn(member) = member {
                        // Retain the presence of a default without hashing its body.
                        if member.default.is_some() {
                            member.default = Some(syn::parse_quote!({}));
                        }
                    }
                }
                symbols.push(rust_symbol(
                    owner.clone(),
                    exposed,
                    (item.trait_token.span.start().line, end),
                    display,
                    api.to_token_stream(),
                    item,
                ));
                for member in &item.items {
                    if let syn::TraitItem::Fn(member) = member {
                        let sig = &member.sig;
                        symbols.push(rust_symbol(
                            format!("{owner}::{}", sig.ident),
                            exposed,
                            (sig.fn_token.span.start().line, member.span().end().line),
                            sig.to_token_stream(),
                            sig.to_token_stream(),
                            member,
                        ));
                    }
                }
            }
            syn::Item::Impl(item) => {
                let ty = &item.self_ty;
                let owner = if let Some((tr, _)) = &item.trait_ {
                    format!(
                        "{prefix}impl {} for {}",
                        tr.to_token_stream(),
                        ty.to_token_stream()
                    )
                } else {
                    format!("{prefix}{}", ty.to_token_stream())
                };
                let mut header = item.clone();
                header.attrs.clear();
                header.items.clear();
                let display = without_empty_body(header.to_token_stream());
                symbols.push(rust_symbol(
                    format!("{owner} [impl]"),
                    false,
                    (item.impl_token.span.start().line, end),
                    display.clone(),
                    display,
                    item,
                ));
                for member in &item.items {
                    if let syn::ImplItem::Fn(member) = member {
                        let (vis, sig) = (&member.vis, &member.sig);
                        let display = quote!(#vis #sig);
                        symbols.push(rust_symbol(
                            format!("{owner}::{}", sig.ident),
                            public(vis),
                            (sig.fn_token.span.start().line, member.span().end().line),
                            display.clone(),
                            display,
                            member,
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

fn make_line_symbol(name: String, public: bool, line_no: usize, display: String) -> Symbol {
    let sig_hash = hash(display.as_bytes());
    Symbol {
        name,
        public,
        display,
        lines: (line_no, line_no),
        overload: None,
        signature_hash: sig_hash,
        full_hash: sig_hash,
    }
}

fn python_symbols(source: &str) -> Vec<Symbol> {
    static PY_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = PY_RE.get_or_init(|| {
        regex::Regex::new(r"^([ \t]*)(async[ \t]+def|def|class)[ \t]+([A-Za-z_][A-Za-z0-9_]*)")
            .expect("valid python symbol regex")
    });
    let mut out = Vec::new();
    let mut class_stack: Vec<(usize, String)> = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let Some(caps) = re.captures(line) else {
            continue;
        };
        let indent = caps[1].len();
        let kind = &caps[2];
        let name = &caps[3];
        while class_stack.last().is_some_and(|(ci, _)| indent <= *ci) {
            class_stack.pop();
        }
        let fq_name = if let Some((_, cls)) = class_stack.last() {
            format!("{cls}.{name}")
        } else {
            name.to_owned()
        };
        let public = !name.starts_with('_');
        let display = line.trim().trim_end_matches(':').to_owned();
        out.push(make_line_symbol(fq_name, public, idx + 1, display));
        if kind == "class" {
            class_stack.push((indent, name.to_owned()));
        }
    }
    out
}

fn go_symbols(source: &str) -> Vec<Symbol> {
    static GO_FUNC_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static GO_TYPE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let func_re = GO_FUNC_RE.get_or_init(|| {
        regex::Regex::new(r"^func[ \t]+(?:\([^)]*\)[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)")
            .expect("valid go func regex")
    });
    let type_re = GO_TYPE_RE.get_or_init(|| {
        regex::Regex::new(r"^type[ \t]+([A-Za-z_][A-Za-z0-9_]*)[ \t]+(struct|interface)\b")
            .expect("valid go type regex")
    });
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(caps) = func_re.captures(trimmed) {
            let name = caps[1].to_owned();
            let public = name.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, public, idx + 1, display));
        } else if let Some(caps) = type_re.captures(trimmed) {
            let name = caps[1].to_owned();
            let public = name.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, public, idx + 1, display));
        }
    }
    out
}

fn c_cpp_symbols(source: &str) -> Vec<Symbol> {
    static C_TYPE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static C_FN_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let type_re = C_TYPE_RE.get_or_init(|| {
        regex::Regex::new(
            r"^(?:typedef[ \t]+)?(?:struct|enum|class|union)[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .expect("valid c type regex")
    });
    let fn_re = C_FN_RE.get_or_init(|| {
        regex::Regex::new(
            r"^[A-Za-z_][A-Za-z0-9_:<>*& \t]*?[ \t*]+([A-Za-z_][A-Za-z0-9_:]*)[ \t]*\([^;]*\)[ \t]*(?:const[ \t]*)?\{?$",
        )
        .expect("valid c fn regex")
    });
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with('#')
            || trimmed.starts_with("if")
            || trimmed.starts_with("for")
            || trimmed.starts_with("while")
            || trimmed.starts_with("switch")
            || trimmed.starts_with("return")
        {
            continue;
        }
        if let Some(caps) = type_re.captures(trimmed) {
            let name = caps[1].to_owned();
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, true, idx + 1, display));
        } else if !line.starts_with([' ', '\t'])
            && let Some(caps) = fn_re.captures(trimmed)
        {
            let name = caps[1].to_owned();
            let public = !trimmed.starts_with("static ");
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, public, idx + 1, display));
        }
    }
    out
}

fn java_symbols(source: &str) -> Vec<Symbol> {
    static JAVA_TYPE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static JAVA_METHOD_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let type_re = JAVA_TYPE_RE.get_or_init(|| {
        regex::Regex::new(
            r"^(?:public|protected|private)?[ \t]*(?:abstract|final|static|sealed)?[ \t]*(?:class|interface|enum|record)[ \t]+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .expect("valid java type regex")
    });
    let method_re = JAVA_METHOD_RE.get_or_init(|| {
        regex::Regex::new(
            r"^(?:public|protected|private)[ \t]+(?:static[ \t]+)?(?:final[ \t]+)?(?:synchronized[ \t]+)?[A-Za-z_][A-Za-z0-9_<>,\[\] \t]*?[ \t]+([A-Za-z_][A-Za-z0-9_]*)[ \t]*\([^;]*\)[ \t]*(?:throws[^{]+)?\{?$",
        )
        .expect("valid java method regex")
    });
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(caps) = type_re.captures(trimmed) {
            let name = caps[1].to_owned();
            let public = trimmed.starts_with("public ");
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, public, idx + 1, display));
        } else if let Some(caps) = method_re.captures(trimmed) {
            let name = caps[1].to_owned();
            let public = trimmed.starts_with("public ");
            let display = trimmed.trim_end_matches('{').trim_end().to_owned();
            out.push(make_line_symbol(name, public, idx + 1, display));
        }
    }
    out
}

#[cfg(test)]
mod multilang_tests {
    use super::*;

    #[test]
    fn extracts_python_go_c_and_java_symbols() {
        let py =
            "class Worker:\n    def run(self):\n        pass\n\nasync def _helper():\n    pass\n";
        let py_syms = extract(Path::new("worker.py"), py);
        assert_eq!(py_syms.len(), 3);
        assert_eq!(py_syms[0].name, "Worker");
        assert_eq!(py_syms[1].name, "Worker.run");
        assert!(!py_syms[2].public);

        let go =
            "type Server struct {\n}\nfunc (s *Server) Start() error {\n}\nfunc helper() {}\n";
        let go_syms = extract(Path::new("server.go"), go);
        assert_eq!(go_syms.len(), 3);
        assert!(go_syms[0].public);
        assert!(go_syms[1].public);
        assert!(!go_syms[2].public);

        let c = "struct Node {\n    int v;\n};\nint compute(int x) {\n    return x;\n}\n";
        let c_syms = extract(Path::new("calc.c"), c);
        assert_eq!(c_syms.len(), 2);
        assert_eq!(c_syms[0].name, "Node");
        assert_eq!(c_syms[1].name, "compute");

        let java = "public class App {\n    public static void main(String[] args) {\n    }\n}\n";
        let java_syms = extract(Path::new("App.java"), java);
        assert_eq!(java_syms.len(), 2);
        assert_eq!(java_syms[0].name, "App");
        assert_eq!(java_syms[1].name, "main");
    }
}
