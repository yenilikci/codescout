//! Splits a source file into searchable chunks: one per function, type or
//! constant, plus one `module` or `component` chunk for what is left over.

use std::{borrow::Cow, ops::Range, path::Path};

use tree_sitter::{LanguageError, Node, Parser, Tree};

/// Change this when the chunks of an unchanged file would differ, so that
/// existing files are indexed again.
pub(crate) const FORMAT: u32 = 3;

pub(crate) const LANGUAGES: [&str; 4] = ["rust", "typescript", "javascript", "vibe"];

pub(crate) const KINDS: [&str; 11] = [
    "module",
    "component",
    "function",
    "class",
    "struct",
    "enum",
    "trait",
    "interface",
    "type",
    "macro",
    "constant",
];

#[derive(Debug, PartialEq)]
pub(crate) struct Chunk {
    pub(crate) kind: &'static str,
    pub(crate) name: String,
    /// The class, trait, `impl` type or component a function belongs to.
    pub(crate) container: Option<String>,
    /// The comments directly above the declaration.
    pub(crate) doc: String,
    pub(crate) code: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Grammar {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    /// A vibe.js component: a TypeScript block next to a template and styles.
    Vibe,
}

impl Grammar {
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "rs" => Some(Self::Rust),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "mjs" | "cjs" | "jsx" => Some(Self::JavaScript),
            "vibe" => Some(Self::Vibe),
            _ => None,
        }
    }

    pub(crate) fn language(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript | Self::Tsx => "typescript",
            Self::JavaScript => "javascript",
            Self::Vibe => "vibe",
        }
    }

    fn parse(self, source: &str) -> Result<Option<Tree>, LanguageError> {
        let language = match self {
            Self::Rust => tree_sitter_rust::LANGUAGE,
            Self::TypeScript | Self::Vibe => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
            Self::JavaScript => tree_sitter_javascript::LANGUAGE,
        };
        let mut parser = Parser::new();
        parser.set_language(&language.into())?;
        let source = match self {
            Self::Vibe => Cow::Owned(only_script(source)),
            Self::Rust => Cow::Owned(open_macros(&mut parser, source)),
            _ => Cow::Borrowed(source),
        };
        Ok(parser.parse(source.as_ref(), None))
    }
}

/// Always returns at least the chunk of the file itself, so every file has a
/// document.
pub(crate) fn split(
    grammar: Grammar,
    file_stem: &str,
    source: &str,
) -> Result<Vec<Chunk>, LanguageError> {
    let (kind, component) = match grammar {
        Grammar::Vibe => ("component", Some(file_stem)),
        _ => ("module", None),
    };
    let mut chunks = vec![Chunk {
        kind,
        name: file_stem.to_owned(),
        container: None,
        doc: String::new(),
        code: source.to_owned(),
        start_line: 1,
        end_line: source.lines().count().max(1),
    }];
    // For each chunk: where it starts, and the parts that became other chunks.
    let mut cuts: Vec<(usize, Vec<Range<usize>>)> = vec![(0, Vec::new())];

    let tree = grammar.parse(source)?;
    // An explicit stack: deeply nested generated code would overflow recursion.
    let mut stack: Vec<(Node<'_>, usize, Option<&str>)> = tree
        .iter()
        .map(|tree| (tree.root_node(), 0, component))
        .collect();

    while let Some((node, mut parent, mut container)) = stack.pop() {
        if let Some((kind, name)) = declaration(node) {
            let outer = with_export(node);
            let (doc, whole) = doc_and_range(outer, source);
            cuts[parent].1.push(whole);
            let start = with_indent(outer.start_byte(), source);
            chunks.push(Chunk {
                kind,
                name: source[name.byte_range()].to_owned(),
                container: container.map(ToOwned::to_owned),
                doc,
                code: source[start..node.end_byte()].to_owned(),
                start_line: outer.start_position().row + 1,
                end_line: node.end_position().row + 1,
            });
            cuts.push((start, Vec::new()));
            // Only the methods of a class or trait become chunks of their own.
            // A function keeps everything inside it.
            if !matches!(kind, "class" | "trait") {
                continue;
            }
            parent = chunks.len() - 1;
            container = Some(&source[name.byte_range()]);
        } else if node.kind() == "impl_item" {
            container = node
                .child_by_field_name("type")
                .map(|ty| &source[ty.byte_range()]);
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev().map(|c| (c, parent, container)));
    }

    for (chunk, (offset, ranges)) in chunks.iter_mut().zip(cuts) {
        if !ranges.is_empty() {
            chunk.code = blank_out(&chunk.code, offset, ranges);
        }
    }
    Ok(chunks)
}

/// Replaces everything outside the `<script>` blocks with spaces. Every byte
/// keeps its position, so the tree also fits the original source.
///
/// shortcut: the tags must stand on lines of their own, as formatters write
/// them; use the vibe.js grammar if that is not enough.
fn only_script(source: &str) -> String {
    let mut script = String::with_capacity(source.len());
    let mut inside = false;
    for line in source.split_inclusive('\n') {
        inside &= !line.starts_with("</script");
        if inside {
            script.push_str(line);
        } else {
            script.push_str(&spaces(line));
        }
        inside |= line.starts_with("<script") && !line.contains("</script");
    }
    script
}

/// As many bytes as `text`, with its line breaks.
fn spaces(text: &str) -> String {
    text.bytes()
        .map(|b| if b == b'\n' { '\n' } else { ' ' })
        .collect()
}

/// Replaces `cfg_rt! {` and its `}` with spaces, because the parser does not
/// look for declarations inside a macro call. Every byte keeps its position,
/// so the tree also fits the original source.
fn open_macros(parser: &mut Parser, source: &str) -> String {
    let mut opened = source.to_owned();
    // Again for the macro calls inside the ones that were opened.
    while let Some(tree) = parser.parse(&opened, None) {
        let mut wrappers = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "macro_invocation" => wrappers.extend(wrapper(parser, node, &opened)),
                // Not function bodies: nothing in them becomes a chunk.
                "source_file"
                | "mod_item"
                | "impl_item"
                | "trait_item"
                | "declaration_list"
                | "expression_statement" => {
                    let mut cursor = node.walk();
                    stack.extend(node.children(&mut cursor));
                }
                _ => {}
            }
        }
        if wrappers.is_empty() {
            break;
        }
        for range in wrappers.into_iter().flatten() {
            let blank = spaces(&opened[range.clone()]);
            opened.replace_range(range, &blank);
        }
    }
    opened
}

/// The bytes before and after the content of a macro call in braces, if the
/// content is plain Rust and not a language of its own.
fn wrapper(parser: &mut Parser, call: Node<'_>, source: &str) -> Option<[Range<usize>; 2]> {
    let mut cursor = call.walk();
    let body = call
        .children(&mut cursor)
        .find(|child| child.kind() == "token_tree")?;
    let content = source[body.byte_range()]
        .strip_prefix('{')?
        .strip_suffix('}')?;
    if parser.parse(content, None)?.root_node().has_error() {
        return None;
    }
    Some([
        call.start_byte()..body.start_byte() + 1,
        body.end_byte() - 1..body.end_byte(),
    ])
}

/// The kind and name node, if this node declares something worth finding.
fn declaration(node: Node<'_>) -> Option<(&'static str, Node<'_>)> {
    let kind = match node.kind() {
        "function_item"
        | "function_signature_item"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_definition" => "function",
        "class_declaration" | "abstract_class_declaration" => "class",
        "struct_item" | "union_item" => "struct",
        "enum_item" | "enum_declaration" => "enum",
        "trait_item" => "trait",
        "interface_declaration" => "interface",
        "type_item" | "type_alias_declaration" => "type",
        "macro_definition" => "macro",
        "const_item" | "static_item" => "constant",
        "variable_declarator" => {
            if node.child_by_field_name("name")?.kind() != "identifier" {
                return None; // destructuring
            }
            if has_function_value(node) {
                "function"
            } else if node.parent()?.parent()?.kind() == "export_statement" {
                "constant"
            } else {
                return None;
            }
        }
        "public_field_definition" | "field_definition" if has_function_value(node) => "function",
        _ => return None,
    };
    let name = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("property"))?;
    Some((kind, name))
}

fn has_function_value(node: Node<'_>) -> bool {
    node.child_by_field_name("value").is_some_and(|value| {
        matches!(
            value.kind(),
            "arrow_function" | "function_expression" | "generator_function"
        )
    })
}

/// The whole statement: `export const f = ...`, not only `f = ...`.
fn with_export(node: Node<'_>) -> Node<'_> {
    let mut outer = node;
    while let Some(parent) = outer.parent().filter(|parent| {
        matches!(
            parent.kind(),
            "lexical_declaration" | "variable_declaration" | "export_statement"
        )
    }) {
        outer = parent;
    }
    outer
}

/// Moves back over the spaces before the first line, so that it lines up with
/// the lines below it.
fn with_indent(start: usize, source: &str) -> usize {
    let before = &source[..start];
    before.trim_end_matches([' ', '\t']).len()
}

/// The comments directly above a declaration, and the bytes both cover.
fn doc_and_range(outer: Node<'_>, source: &str) -> (String, Range<usize>) {
    let mut comments = Vec::new();
    let mut first = outer;
    while let Some(previous) = first.prev_sibling() {
        let is_comment = matches!(
            previous.kind(),
            "comment" | "line_comment" | "block_comment"
        );
        // Rust doc comments include their line break, so the node's own end
        // position can be one row too far.
        let text = source[previous.byte_range()].trim_end();
        let last_row = previous.start_position().row + text.matches('\n').count();
        let is_adjacent = first.start_position().row <= last_row + 1;
        if !is_adjacent || !(is_comment || previous.kind() == "attribute_item") {
            break;
        }
        if is_comment {
            comments.push(text);
        }
        first = previous;
    }
    comments.reverse();
    (comments.join("\n"), first.start_byte()..outer.end_byte())
}

/// Removes `ranges` but keeps their line breaks, so line numbers stay right.
fn blank_out(code: &str, offset: usize, mut ranges: Vec<Range<usize>>) -> String {
    ranges.sort_by_key(|range| range.start);
    let mut kept = String::with_capacity(code.len());
    let mut position = 0;
    for range in ranges {
        let start = range.start.saturating_sub(offset).max(position);
        let end = range.end.saturating_sub(offset).clamp(start, code.len());
        kept.push_str(&code[position..start]);
        kept.extend(code[start..end].matches('\n'));
        position = end;
    }
    kept.push_str(&code[position..]);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(chunks: &[Chunk]) -> Vec<(&str, &str, Option<&str>, usize)> {
        chunks
            .iter()
            .map(|c| {
                (
                    c.kind,
                    c.name.as_str(),
                    c.container.as_deref(),
                    c.start_line,
                )
            })
            .collect()
    }

    #[test]
    fn splits_rust() {
        let source = r"//! Crate docs.

/// Retries a call.
/// Twice.
#[inline]
pub fn retry() {
    fn nested() {}
}

struct Client { url: String }

impl<T> Client<T> {
    // Sends it.
    fn send(&self) {}
}

trait Store { fn get(&self); }
static LEFT: u8 = 1;
use std::fs;
";
        let chunks = split(Grammar::Rust, "client", source).unwrap();
        assert_eq!(
            summary(&chunks),
            [
                ("module", "client", None, 1),
                ("function", "retry", None, 6),
                ("struct", "Client", None, 10),
                ("function", "send", Some("Client<T>"), 14),
                ("trait", "Store", None, 17),
                ("function", "get", Some("Store"), 17),
                ("constant", "LEFT", None, 18),
            ]
        );
        assert_eq!(chunks[1].doc, "/// Retries a call.\n/// Twice.");
        assert!(chunks[1].code.contains("nested"));
        assert_eq!(chunks[3].doc, "// Sends it.");
        assert_eq!(chunks[3].code, "    fn send(&self) {}");
        assert!(!chunks[4].code.contains("get"));

        let module = &chunks[0].code;
        assert!(module.contains("use std::fs") && !module.contains("retry"));
        assert_eq!(module.lines().count(), source.lines().count());
    }

    #[test]
    fn splits_typescript() {
        let source = r#"import { x } from "y";

/** Waits, then calls. */
export const debounce = (fn: () => void) => { const local = () => 1; };
export const LIMIT = 3, OTHER = 4;
const hidden = 5;
const { a } = x;

export default class Queue<T> {
  size = 0;
  // Adds one.
  push(item: T) { this.size++; }
  drain = async () => {};
}
interface Options { ms: number }
type Id = string;
test("works", () => { expect(hidden).toBe(5); });
"#;
        let chunks = split(Grammar::TypeScript, "queue", source).unwrap();
        assert_eq!(
            summary(&chunks),
            [
                ("module", "queue", None, 1),
                ("function", "debounce", None, 4),
                ("constant", "LIMIT", None, 5),
                ("constant", "OTHER", None, 5),
                ("class", "Queue", None, 9),
                ("function", "push", Some("Queue"), 12),
                ("function", "drain", Some("Queue"), 13),
                ("interface", "Options", None, 15),
                ("type", "Id", None, 16),
            ]
        );
        assert_eq!(chunks[1].doc, "/** Waits, then calls. */");
        assert!(chunks[1].code.starts_with("export const debounce"));
        assert!(chunks[4].code.contains("size = 0") && !chunks[4].code.contains("push"));
        let last = chunks[0].code.lines().nth(16).unwrap();
        assert!(last.starts_with("test(\"works\""));
    }

    #[test]
    fn splits_a_vibe_component() {
        let source = r#"<script setup lang="ts">
const { label } = defineProps<{ label: string }>();

// Copies "é".
const copy = async () => {};
</script>

<template>
  <button @click="copy">{{ label }} é</button>
</template>

<script lang="ts">
export type Size = 'sm';
</script>
"#;
        let chunks = split(Grammar::Vibe, "CopyButton", source).unwrap();
        assert_eq!(
            summary(&chunks),
            [
                ("component", "CopyButton", None, 1),
                ("function", "copy", Some("CopyButton"), 5),
                ("type", "Size", Some("CopyButton"), 13),
            ]
        );
        assert_eq!(chunks[1].doc, "// Copies \"é\".");
        assert_eq!(chunks[2].code, "export type Size = 'sm';");
        let component = &chunks[0].code;
        assert!(component.contains("defineProps") && component.contains("<button"));
        assert!(!component.contains("async"));
        assert_eq!(component.lines().count(), source.lines().count());
    }

    #[test]
    fn a_blank_line_separates_a_comment_from_a_declaration() {
        let chunks = split(Grammar::JavaScript, "a", "// Licence\n\nfunction f() {}\n").unwrap();
        assert_eq!(chunks[1].doc, "");
        assert!(chunks[0].code.contains("Licence"));
    }

    #[test]
    fn broken_and_empty_files_still_give_a_module() {
        for source in ["", "fn (((", "é ünï }}}"] {
            let chunks = split(Grammar::Rust, "x", source).unwrap();
            assert_eq!(chunks[0].kind, "module");
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() {
        let source = format!("x = {}1{};", "[".repeat(50_000), "]".repeat(50_000));
        assert_eq!(split(Grammar::JavaScript, "x", &source).unwrap().len(), 1);
    }

    #[test]
    fn finds_declarations_inside_macro_calls() {
        let source = "\
cfg_rt! {
    /// Starts a tâsk.
    pub fn spawn() {
        select! { a => {} }
    }

    cfg_time! {
        pub struct Sleep;
    }
}

impl Runtime {
    cfg_rt! {
        pub fn block_on(&self) {}
    }
}

lazy_static! {
    static ref CACHE: u8 = 1;
}

routes! {
    GET / => index,
}

fn after() {}
";
        let chunks = split(Grammar::Rust, "rt", source).unwrap();
        assert_eq!(
            summary(&chunks),
            [
                ("module", "rt", None, 1),
                ("function", "spawn", None, 3),
                ("struct", "Sleep", None, 8),
                ("function", "block_on", Some("Runtime"), 14),
                ("constant", "CACHE", None, 19),
                ("function", "after", None, 26),
            ]
        );
        assert_eq!(chunks[1].doc, "/// Starts a tâsk.");
        assert!(chunks[1].code.contains("select! { a => {} }"));
        assert!(chunks[0].code.contains("cfg_rt! {"));
        assert!(chunks[0].code.contains("=> index"));
        assert!(!chunks[0].code.contains("fn spawn"));
    }
}
