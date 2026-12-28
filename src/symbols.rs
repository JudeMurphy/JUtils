//! Tree-sitter syntax index. All byte spans refer to a caller-validated, immutable file version.
//! Matching names is advisory: syntax alone cannot resolve aliases, overloads or dynamic calls.
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    io,
    mem::size_of,
    ops::ControlFlow,
    path::Path,
};
use tree_sitter::{Language, Node, ParseOptions, Parser};

pub struct Source<'a> {
    pub path: &'a str,
    pub data: &'a [u8],
    pub symbols: &'a Symbols,
}

#[derive(Default)]
pub struct Symbols {
    definitions: Vec<Definition>,
    references: Vec<Reference>,
    imports: Vec<Site>,
    tests: bool,
    errors: bool,
}

impl Symbols {
    /// First and last line of the innermost function that contains this line.
    pub(crate) fn function_around(&self, line: usize) -> Option<(usize, usize)> {
        self.definitions
            .iter()
            .filter(|d| d.kind == "function")
            .map(|d| (d.body.line as usize, d.end_line as usize))
            .filter(|(a, b)| (*a..=*b).contains(&line))
            .min_by_key(|(a, b)| b - a)
    }

    pub fn weight(&self) -> usize {
        self.definitions.capacity() * size_of::<Definition>()
            + self.references.capacity() * size_of::<Reference>()
            + self.imports.capacity() * size_of::<Site>()
    }
}

// Parsed trees and source copies can be much larger than this retained index.
#[derive(Clone, Copy)]
struct Site {
    start: u32,
    end: u32,
    line: u32,
}

impl Site {
    fn of(node: Node<'_>) -> Self {
        Self {
            start: node.start_byte() as u32,
            end: node.end_byte() as u32,
            line: node.start_position().row as u32 + 1,
        }
    }

    fn raw(self, data: &[u8]) -> &[u8] {
        &data[self.start as usize..self.end as usize]
    }

    fn text(self, data: &[u8]) -> &str {
        std::str::from_utf8(self.raw(data)).expect("tree-sitter ranges in validated UTF-8")
    }
}

struct Definition {
    name: Site,
    body: Site,
    end_line: u32,
    kind: &'static str,
}

impl Definition {
    fn describe(&self, path: &str, data: &[u8], full: bool, clipped: &mut bool) -> Value {
        let body = self.body.text(data);
        let code = excerpt(body, full, clipped);
        json!({"path":path,"line":self.body.line,"end":self.end_line,"name":self.name.text(data),
            "kind":self.kind,"excerpt":code,"clipped":code.len()!=body.len()})
    }
}

struct Reference {
    name: Site,
    owner: u32,
    call: bool,
}

fn language(path: &str) -> Option<Language> {
    Some(
        match Path::new(path).extension()?.to_str()? {
            "rs" => tree_sitter_rust::LANGUAGE,
            "py" | "pyi" => tree_sitter_python::LANGUAGE,
            "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE,
            "ts" | "cts" | "mts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            "tsx" => tree_sitter_typescript::LANGUAGE_TSX,
            _ => return None,
        }
        .into(),
    )
}

pub fn supported(path: &str) -> bool {
    language(path).is_some()
}

fn test_path(path: &str) -> bool {
    path.split('/').any(|s| {
        matches!(
            s,
            "tests" | "test" | "__tests__" | "spec" | "tests.rs" | "tests.py"
        ) || s.starts_with("test_")
            || s.ends_with("_test.py")
            || s.contains(".test.")
            || s.contains(".spec.")
            || s.ends_with("_tests.rs")
    })
}

fn definition(node: Node<'_>, outer: bool) -> Option<(&'static str, Node<'_>)> {
    let kind = match node.kind() {
        "function_item"
        | "function_signature_item"
        | "function_definition"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_definition"
        | "method_signature"
        | "function_signature" => "function",
        "struct_item"
        | "class_definition"
        | "class_declaration"
        | "abstract_class_declaration"
        | "enum_item"
        | "enum_declaration"
        | "trait_item"
        | "interface_declaration"
        | "type_item"
        | "type_alias_declaration"
        | "union_item" => "type",
        "mod_item" => "module",
        "macro_definition" => "macro",
        "const_item" | "static_item" => "binding",
        "assignment" if outer => {
            let name = node.child_by_field_name("left")?;
            return (name.kind() == "identifier").then_some(("binding", name));
        }
        "variable_declarator" => match node.child_by_field_name("value")?.kind() {
            "arrow_function" | "function_expression" | "generator_function" => "function",
            _ if outer => "binding",
            _ => return None,
        },
        _ => return None,
    };
    let name = node.child_by_field_name("name")?;
    (!name.is_missing() && is_identifier(name)).then_some((kind, name))
}

fn is_identifier(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "identifier"
            | "type_identifier"
            | "field_identifier"
            | "property_identifier"
            | "private_property_identifier"
            | "shorthand_property_identifier"
    )
}

fn callee(node: Node<'_>) -> Option<Node<'_>> {
    let mut target = node.child_by_field_name(match node.kind() {
        "call" | "call_expression" => "function",
        "new_expression" => "constructor",
        "macro_invocation" => "macro",
        _ => return None,
    })?;
    loop {
        target = match target.kind() {
            "scoped_identifier" => target.child_by_field_name("name")?,
            "field_expression" => target.child_by_field_name("field")?,
            "member_expression" => target.child_by_field_name("property")?,
            "attribute" => target.child_by_field_name("attribute")?,
            "generic_function" => target.child_by_field_name("function")?,
            "parenthesized_expression" => target.named_child(0)?,
            _ => return is_identifier(target).then_some(target),
        };
    }
}

pub fn parse(path: &str, bytes: &[u8]) -> io::Result<Symbols> {
    let limit = || io::Error::other("syntax index limit exceeded, narrow the selection");
    if bytes.len() > 2 << 20 {
        return Err(limit());
    }
    if memchr::memchr(0, bytes).is_some() || std::str::from_utf8(bytes).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected UTF-8 source without NUL",
        ));
    }
    let mut parser = Parser::new();
    let grammar = language(path).ok_or_else(|| io::Error::other("unsupported source language"))?;
    parser.set_language(&grammar).map_err(io::Error::other)?;
    // Bound work on pathological input before constructing the whole parse tree.
    let mut checks = 0;
    let mut check = |_: &tree_sitter::ParseState| {
        checks += 1;
        if checks > 1800 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let tree = parser
        .parse_with_options(
            &mut |offset, _| bytes.get(offset..).unwrap_or_default(),
            None,
            Some(ParseOptions::new().progress_callback(&mut check)),
        )
        .ok_or_else(limit)?;
    let mut symbols = Symbols {
        tests: test_path(path),
        errors: tree.root_node().has_error(),
        ..Symbols::default()
    };
    let mut cursor = tree.walk();
    let mut scopes = Vec::<(u32, usize)>::new();
    let mut calls = Vec::new();
    'walk: loop {
        let node = cursor.node();
        let depth = cursor.depth();
        if depth > 1024 || symbols.definitions.len() > 65536 {
            return Err(limit());
        }
        while scopes.last().is_some_and(|&(d, _)| d >= depth) {
            scopes.pop();
        }
        if node.is_named() {
            let kind = node.kind();
            if let Some((kind, name)) = definition(node, scopes.is_empty()) {
                scopes.push((depth, symbols.definitions.len()));
                let name = Site::of(name);
                symbols.tests |= name.text(bytes).starts_with("test_");
                symbols.definitions.push(Definition {
                    name,
                    kind,
                    body: Site::of(node),
                    end_line: node.end_position().row as u32 + 1,
                });
            } else if is_identifier(node) && !node.is_missing() {
                let name = Site::of(node);
                let owner = scopes.last().map_or(u32::MAX, |&(_, i)| i as u32);
                let call = calls.last() == Some(&node.id());
                if call {
                    calls.pop();
                }
                if symbols
                    .definitions
                    .get(owner as usize)
                    .is_none_or(|d| d.name.start != name.start)
                {
                    symbols.references.push(Reference { name, owner, call });
                }
            } else if let Some(target) = callee(node) {
                let name = Site::of(target).text(bytes);
                symbols.tests |= matches!(name, "it" | "test" | "describe");
                if name == "require" {
                    symbols.imports.push(Site::of(node));
                }
                calls.push(target.id());
            } else if matches!(
                kind,
                "use_declaration"
                    | "extern_crate_declaration"
                    | "import_statement"
                    | "import_from_statement"
                    | "import_alias"
            ) || kind == "export_statement"
                && node.child_by_field_name("source").is_some()
            {
                symbols.imports.push(Site::of(node));
            } else if kind == "attribute_item" {
                symbols.tests |= Site::of(node)
                    .text(bytes)
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|s| s == "test");
            }
        }
        if !cursor.goto_first_child() {
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
            }
        }
    }
    symbols.references.sort_unstable_by(|a, b| {
        a.name
            .raw(bytes)
            .cmp(b.name.raw(bytes))
            .then_with(|| a.name.start.cmp(&b.name.start))
    });
    Ok(symbols)
}

// Reserve a separate share for each result type. A single long body cannot crowd
// all callers or tests out of a compact reply.
struct Rows {
    items: Vec<Value>,
    remaining: usize,
    omitted: usize,
}

impl Rows {
    fn new(full: bool, kib: usize) -> Self {
        Self {
            items: Vec::new(),
            remaining: if full { 256 << 10 } else { kib << 10 },
            omitted: 0,
        }
    }

    fn add(&mut self, row: impl FnOnce() -> Value) -> io::Result<()> {
        if self.remaining > 0 {
            let item = row();
            let size = serde_json::to_vec(&item)?.len() + 1;
            if size <= self.remaining {
                self.remaining -= size;
                self.items.push(item);
                return Ok(());
            }
            self.remaining = 0;
        }
        self.omitted += 1;
        Ok(())
    }
}

fn excerpt<'a>(s: &'a str, full: bool, clipped: &mut bool) -> &'a str {
    if full || s.len() <= 1024 {
        return s;
    }
    *clipped = true;
    &s[..s.floor_char_boundary(1024)]
}

fn terms(text: &str) -> io::Result<Vec<String>> {
    let parts: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|word| {
            let lower = word.to_lowercase();
            if lower.len() > 5
                && let Some(base) = lower.strip_suffix("ing")
            {
                return base.to_owned();
            }
            lower
        })
        .collect();
    if parts.len() > 32 || (!text.is_empty() && parts.is_empty()) {
        return Err(io::Error::other("expected 1..32 symbol terms"));
    }
    Ok(parts)
}

// Use the exact bytes that supplied the syntax tree, even if the path has since changed.
fn snippet(path: &str, data: &[u8], site: Site, role: &str, test: bool) -> Value {
    let at = site.start as usize;
    let left = at.saturating_sub(480);
    let right = data.len().min(at + 544);
    let mut start = memchr::memrchr_iter(b'\n', &data[left..at])
        .nth(2)
        .map_or(left, |i| left + i + 1);
    let mut end = memchr::memchr_iter(b'\n', &data[at..right])
        .nth(2)
        .map_or(right, |i| at + i);
    while data[start] & 0xc0 == 0x80 {
        start += 1;
    }
    while end < data.len() && data[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    let first = site.line as usize - memchr::memchr_iter(b'\n', &data[start..at]).count();
    let clipped =
        (start > 0 && data[start - 1] != b'\n') || (end < data.len() && data[end] != b'\n');
    json!({"path":path,"role":role,"test":test,"line":site.line,"start":first,
        "clipped":clipped,"text":std::str::from_utf8(&data[start..end]).unwrap()})
}

pub fn query(
    sources: &[Source<'_>],
    text: &str,
    changes: &[(String, usize, usize)],
    full: bool,
) -> io::Result<Value> {
    let text = text.trim();
    if (text.is_empty() && changes.is_empty()) || text.len() > 4096 {
        return Err(io::Error::other(
            "expected a query up to 4096 bytes or changed ranges",
        ));
    }
    let mut definitions = Rows::new(full, 22);
    let mut references = Rows::new(full, 5);
    let mut callers = Rows::new(full, 7);
    let mut imports = Rows::new(full, 7);
    let mut dependencies = Rows::new(full, 4);
    let mut callees = Rows::new(full, 4);
    let mut called = HashSet::new();
    let mut impacted = Rows::new(full, 5);
    let mut tests = Rows::new(full, 5);
    let mut errors = Rows::new(full, 3);
    let mut snippets = Rows::new(false, 12);
    let mut samples = [0; 3];
    let mut sample = |path: &str, data: &[u8], site: Site, role: &str, test: bool| {
        let slot = if role == "definition" {
            0
        } else if test {
            2
        } else {
            1
        };
        if samples[slot] < 4 {
            samples[slot] += 1;
            snippets.add(|| snippet(path, data, site, role, test))?;
        }
        Ok::<_, io::Error>(())
    };
    let mut clipped = false;

    let exact = !text.is_empty()
        && sources.iter().any(|s| {
            s.symbols
                .definitions
                .iter()
                .any(|d| d.name.text(s.data) == text)
        });
    let words = if exact { Vec::new() } else { terms(text)? };
    let by_name = |name: &str| {
        if exact || text.is_empty() {
            return !text.is_empty() && name == text;
        }
        let lower = name.to_lowercase();
        words.iter().all(|word| lower.contains(word))
    };
    let mut names = BTreeSet::new();
    if !text.is_empty() {
        names.insert(text);
    }
    let mut paths = BTreeSet::new();
    let mut candidate_tests = BTreeSet::new();
    let mut ranges = std::collections::HashMap::<_, Vec<_>>::new();
    let mut modules = HashSet::new();
    for (path, start, end) in changes {
        paths.insert(path.as_str());
        ranges
            .entry(path.as_str())
            .or_default()
            .push((*start, *end));
        if let Some(stem) = Path::new(path).file_stem().and_then(|s| s.to_str()) {
            modules.insert(stem);
        }
    }
    for spans in ranges.values_mut() {
        spans.sort_unstable();
        for i in 1..spans.len() {
            spans[i].1 = spans[i].1.max(spans[i - 1].1);
        }
    }
    for source in sources {
        let Source {
            path,
            data,
            symbols,
        } = *source;
        if symbols.errors {
            errors.add(|| json!(path))?;
        }
        let lines = ranges.get(path);
        let mut selected = HashSet::new();
        for (i, def) in symbols.definitions.iter().enumerate() {
            let name = def.name.text(data);
            let changed = lines.is_some_and(|spans| {
                let i = spans.partition_point(|&(lo, _)| lo <= def.end_line as usize);
                i > 0 && spans[i - 1].1 >= def.body.line as usize
            });
            if !changed && !by_name(name) {
                continue;
            }
            selected.insert(i as u32);
            paths.insert(path);
            names.insert(name);
            definitions.add(|| def.describe(path, data, full, &mut clipped))?;
            sample(path, data, def.name, "definition", symbols.tests)?;
        }
        if !selected.is_empty() {
            for r in &symbols.references {
                if r.call && selected.contains(&r.owner) {
                    called.insert(r.name.text(data));
                    dependencies
                        .add(|| json!({"path":path,"line":r.name.line,"name":r.name.text(data)}))?;
                }
            }
        }
    }

    // Include the immediate implementation behind a wrapper, once per declaration.
    // Do not extend the reverse impact walk with these forward edges.
    if !called.is_empty() {
        for source in sources {
            for def in &source.symbols.definitions {
                let name = def.name.text(source.data);
                if def.kind == "function" && called.contains(name) && !names.contains(name) {
                    callees.add(|| def.describe(source.path, source.data, full, &mut clipped))?;
                }
            }
        }
    }

    // Seed impacted files from direct references. Continue through callers for
    // wrappers between a changed symbol and its tests. No runtime dispatch implied.
    let mut seen: HashSet<_> = names.iter().copied().collect();
    for depth in 0..4 {
        if names.is_empty() {
            break;
        }
        let mut next = BTreeSet::new();
        for &Source {
            path,
            data,
            symbols,
        } in sources
        {
            let mut record = |r: &Reference, name: &str| -> io::Result<()> {
                paths.insert(path);
                let owner = symbols
                    .definitions
                    .get(r.owner as usize)
                    .map(|d| d.name.text(data));
                if depth == 0 && r.call {
                    sample(path, data, r.name, "caller", symbols.tests)?;
                } else if symbols.tests {
                    sample(path, data, r.name, "test", true)?;
                }
                if depth == 0 {
                    references.add(
                        || json!({"path":path,"line":r.name.line,"byte":r.name.start,"name":name}),
                    )?;
                    if r.call {
                        callers.add(|| {
                            json!({"path":path,"line":r.name.line,"byte":r.name.start,
                            "name":name,"caller":owner})
                        })?;
                    }
                }
                if let Some(symbol) = owner
                    && seen.insert(symbol)
                {
                    next.insert(symbol);
                }
                Ok(())
            };
            let refs = &symbols.references;
            if refs.is_empty() {
                continue;
            }
            // Sparse lookups use the sorted postings. For a large change set
            // walking each posting once costs less than one search per name.
            if names.len() * (refs.len().ilog2() as usize + 1) < refs.len() {
                for &name in &names {
                    let first = refs.partition_point(|r| r.name.raw(data) < name.as_bytes());
                    for r in &refs[first..] {
                        if r.name.raw(data) != name.as_bytes() {
                            break;
                        }
                        record(r, name)?;
                    }
                }
            } else {
                for r in refs {
                    let name = r.name.text(data);
                    if names.contains(name) {
                        record(r, name)?;
                    }
                }
            }
        }
        names = next;
    }

    for source in sources {
        let Source {
            path,
            data,
            symbols,
        } = *source;
        if !modules.is_empty()
            && symbols.imports.iter().any(|site| {
                site.text(data)
                    .split(|c: char| c != '_' && !c.is_alphanumeric())
                    .any(|s| modules.contains(s))
            })
        {
            paths.insert(path);
        }
        if !paths.contains(path) {
            continue;
        }
        if symbols.tests {
            candidate_tests.insert(path);
        }
        for site in &symbols.imports {
            imports.add(||json!({"path":path, "line":site.line,"text":excerpt(site.text(data),full,&mut clipped)}))?;
        }
    }
    for path in paths {
        impacted.add(|| json!(path))?;
    }
    for path in candidate_tests {
        tests.add(|| json!(path))?;
    }

    let mut result = json!({"advisory":true, "truncated":clipped, "snippets":snippets.items});
    for (label, rows) in [
        ("definitions", definitions),
        ("references", references),
        ("callers", callers),
        ("imports", imports),
        ("dependencies", dependencies),
        ("callees", callees),
        ("impacted", impacted),
        ("tests", tests),
        ("parse_errors", errors),
    ] {
        if rows.omitted > 0 {
            if full {
                return Err(io::Error::other(
                    "full context exceeds 256 KiB, narrow the selection",
                ));
            }
            result["omitted"][label] = json!(rows.omitted);
            result["truncated"] = Value::Bool(true);
        }
        result[label] = Value::Array(rows.items);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(
        files: &[(&str, &str)],
        text: &str,
        changes: &[(String, usize, usize)],
        full: bool,
    ) -> Value {
        let parsed: Vec<_> = files
            .iter()
            .map(|(p, s)| parse(p, s.as_bytes()).unwrap())
            .collect();
        let input: Vec<_> = files
            .iter()
            .zip(&parsed)
            .map(|(&(path, src), symbols)| Source {
                path,
                data: src.as_bytes(),
                symbols,
            })
            .collect();
        query(&input, text, changes, full).unwrap()
    }

    #[test]
    fn include_direct_callees_once_without_expanding_impact() {
        let files = [
            (
                "src/lib.rs",
                "fn wrapper() { check(); check(); wrapper(); }",
            ),
            ("src/helper.rs", "fn check() { inner(); } fn inner() {}"),
            ("tests/unrelated.rs", "fn t() { check(); }"),
        ];
        let result = analyze(&files, "wrapper", &[], false);
        assert_eq!(result["callees"].as_array().unwrap().len(), 1);
        assert_eq!(result["callees"][0]["excerpt"], "fn check() { inner(); }");
        assert_eq!(result["tests"], json!([]));
        assert_eq!(result["impacted"], json!(["src/lib.rs"]));
    }

    #[test]
    fn rust_declarations_calls_and_test_selection() {
        let files = [
            (
                "src/pay.rs",
                "use super::tax;\npub fn process_payment() { tax::apply(); }\nfn pay() { process_payment(); }\n// process_payment()\nconst X: &str = \"process_payment()\";",
            ),
            (
                "tests/check.rs",
                "use app::pay;\n#[test]\nfn check() { pay(); }",
            ),
            ("tests/other.rs", "#[test] fn unused() { ignore(); }"),
        ];
        let result = analyze(&files, "payment processing", &[], false);
        assert_eq!(result["definitions"][0]["name"], "process_payment");
        assert_eq!(result["definitions"][0]["line"], 2);
        assert_eq!(result["dependencies"][0]["name"], "apply");
        assert_eq!(result["imports"][0]["text"], "use super::tax;");
        assert_eq!(result["references"].as_array().unwrap().len(), 1);
        assert_eq!(result["callers"][0]["caller"], "pay");
        assert_eq!(result["tests"], json!(["tests/check.rs"]));
        assert_eq!(result["truncated"], false);
        let delta = analyze(&files, "", &[("src/pay.rs".into(), 2, 2)], false);
        assert_eq!(delta["definitions"], result["definitions"]);
        assert_eq!(delta["tests"], result["tests"]);
    }

    #[test]
    fn typescript_javascript_and_python() {
        let files = [
            (
                "src/file.tsx",
                "export const renderView = (n: number) => <b>{n}</b>;",
            ),
            (
                "tests/file.test.ts",
                "import * as view from '../src/file';\nfunction check() { view.renderView(2); }",
            ),
            ("util.js", "export function helper() { renderView(3); }"),
            (
                "test_util.py",
                "from lib import view\nclass Tests:\n    def test_view(self):\n        return view.renderView(1)\n",
            ),
        ];
        let ctx = analyze(&files, "renderView", &[], false);
        assert_eq!(ctx["parse_errors"], json!([]));
        assert_eq!(ctx["definitions"].as_array().unwrap().len(), 1);
        assert_eq!(ctx["definitions"][0]["kind"], "function");
        let owners: Vec<_> = ctx["callers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["caller"])
            .collect();
        assert_eq!(owners, ["check", "helper", "test_view"]);
        assert_eq!(ctx["tests"], json!(["test_util.py", "tests/file.test.ts"]));
        assert_eq!(ctx["imports"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn exact_names_and_removed_modules() {
        let files = [
            ("m.py", "def café(): return 1\ndef CAFÉ(): return 2\n"),
            ("test_other.py", "from vanished import ping\n"),
        ];
        let exact = analyze(&files, "café", &[], false);
        assert_eq!(exact["definitions"].as_array().unwrap().len(), 1);
        let whole = analyze(&files, "", &[("m.py".into(), 1, usize::MAX)], false);
        assert_eq!(whole["definitions"].as_array().unwrap().len(), 2);
        let gone = analyze(&files, "", &[("vanished.py".into(), 0, 0)], false);
        assert_eq!(gone["impacted"], json!(["test_other.py", "vanished.py"]));
        assert_eq!(gone["tests"], json!(["test_other.py"]));
    }

    #[test]
    fn explicit_output_limits_and_unicode_boundaries() {
        let source = format!(
            "fn café() {{ /* {} */ }}\nfn check() {{ {} }}",
            "🌎".repeat(400),
            "café();".repeat(750)
        );
        let files = [("main.rs", source.as_str())];
        let limited = analyze(&files, "café", &[], false);
        assert_eq!(limited["truncated"], true);
        assert_eq!(limited["definitions"][0]["clipped"], true);
        assert!(limited["omitted"]["callers"].as_u64().unwrap() > 0);
        assert!(serde_json::to_vec(&limited).unwrap().len() < 65536);
        let full = analyze(&files, "café", &[], true);
        assert_eq!(full["truncated"], false);
        assert_eq!(full["callers"].as_array().unwrap().len(), 750);
        assert_eq!(
            full["definitions"][0]["excerpt"],
            source.lines().next().unwrap()
        );
    }

    #[test]
    fn malformed_sources_and_limits() {
        assert!(!supported("ignored.txt"));
        assert!(supported("test.mjs"));
        assert!(parse("x.rs", &[0xff]).is_err());
        assert!(parse("x.rs", b"\0").is_err());
        assert!(parse("x.rs", &vec![b' '; (2 << 20) + 1]).is_err());
        assert!(query(&[], " ", &[], false).is_err());
        let invalid = analyze(&[("bad.rs", "pub fn run() {\n")], "run", &[], false);
        assert_eq!(invalid["parse_errors"], json!(["bad.rs"]));
        let deep = format!("fn f() {{ {}1{}; }}", "(".repeat(1200), ")".repeat(1200));
        assert!(parse("x.rs", deep.as_bytes()).is_err());
    }
}
