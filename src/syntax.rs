//! The structure of source files, from tree-sitter.
//!
//! A parse tree is reduced to a list of [`Scope`]s — line ranges for
//! functions, classes and the branches of compound statements — which is all
//! the scope marker, folding, motions and text objects need.

use std::path::Path;

use crate::document::source::common_ends;

use tree_sitter::{InputEdit, Language, Node, Parser, Point, Tree};

/// What kind of construct a [`Scope`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// A function or method.
    Function,
    /// A class, struct, enum, trait, `impl` or module.
    Class,
    /// A branch, loop or other compound statement.
    Block,
}

/// A multi-line construct, as 0-based inclusive line numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    /// What it is.
    pub kind: ScopeKind,
    /// First line (the header).
    pub start: usize,
    /// Last line.
    pub end: usize,
    /// The lines of its body, without the header and closing brace.
    pub inner: Option<(usize, usize)>,
}

impl Scope {
    fn contains(&self, row: usize) -> bool {
        self.start <= row && row <= self.end
    }
}

/// The scopes of one file, ordered by first line, outer before inner.
#[derive(Debug, Default)]
pub struct Outline {
    /// All scopes.
    pub scopes: Vec<Scope>,
    /// The parse tree, to update instead of starting over after an edit.
    tree: Option<Tree>,
}

#[derive(Clone, Copy)]
enum Lang {
    Rust,
    Python,
    /// JavaScript and TypeScript, which share their node names.
    JavaScript,
}

fn lang_of(path: &Path) -> Option<(Lang, Language)> {
    match path.extension()?.to_str()? {
        "rs" => Some((Lang::Rust, tree_sitter_rust::LANGUAGE.into())),
        "py" | "pyi" => Some((Lang::Python, tree_sitter_python::LANGUAGE.into())),
        "js" | "jsx" | "mjs" | "cjs" => {
            Some((Lang::JavaScript, tree_sitter_javascript::LANGUAGE.into()))
        }
        "ts" | "mts" | "cts" => {
            Some((Lang::JavaScript, tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()))
        }
        "tsx" => Some((Lang::JavaScript, tree_sitter_typescript::LANGUAGE_TSX.into())),
        _ => None,
    }
}

/// Whether [`Outline::parse`] understands this file's language.
pub fn is_supported(path: &Path) -> bool {
    lang_of(path).is_some()
}

impl Outline {
    /// Parses `text`, or returns `None` for unsupported languages. Syntax
    /// errors still yield the scopes that could be recognized.
    pub fn parse(text: &str, path: &Path) -> Option<Outline> {
        Self::parse_with(text, path, None)
    }

    /// The outline of `text`, given that `self` is the outline of `old` in the
    /// same language: only the part around the change is parsed again.
    pub fn update(&self, old: &str, text: &str, path: &Path) -> Option<Outline> {
        let tree = self.tree.clone().map(|mut tree| {
            let (prefix, suffix) = common_ends(old.as_bytes(), text.as_bytes());
            let point = |text: &str, at: usize| {
                let before = &text.as_bytes()[..at];
                let line = before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
                Point::new(before.iter().filter(|&&b| b == b'\n').count(), at - line)
            };
            let (old_end, new_end) = (old.len() - suffix, text.len() - suffix);
            tree.edit(&InputEdit {
                start_byte: prefix,
                old_end_byte: old_end,
                new_end_byte: new_end,
                start_position: point(old, prefix),
                old_end_position: point(old, old_end),
                new_end_position: point(text, new_end),
            });
            tree
        });
        Self::parse_with(text, path, tree)
    }

    fn parse_with(text: &str, path: &Path, old: Option<Tree>) -> Option<Outline> {
        let (lang, grammar) = lang_of(path)?;
        let mut parser = Parser::new();
        parser.set_language(&grammar).ok()?;
        let tree = parser.parse(text, old.as_ref())?;

        let mut scopes = Vec::new();
        // Iterative walk: deeply nested files must not overflow the stack.
        // Each node comes with the first line of its decorators, if any:
        // `Node::parent` searches from the root, too slow to ask every node.
        let mut stack = vec![(tree.root_node(), None)];
        while let Some((node, decorated)) = stack.pop() {
            // Scopes span several lines, so nothing inside one line matters.
            if node.start_position().row == node.end_position().row {
                continue;
            }
            collect(lang, node, decorated, &mut scopes);
            let decorated = (node.kind() == "decorated_definition").then(|| node.start_position().row);
            let mut cursor = node.walk();
            stack.extend(node.children(&mut cursor).map(|child| (child, decorated)));
        }
        scopes.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
        scopes.dedup_by_key(|s| (s.start, s.end));
        Some(Outline { scopes, tree: Some(tree) })
    }

    /// The smallest scope containing `row`.
    pub fn innermost(&self, row: usize) -> Option<Scope> {
        self.find(row, |_| true)
    }

    /// The smallest scope containing `row` that satisfies `keep`.
    pub fn find(&self, row: usize, keep: impl Fn(&Scope) -> bool) -> Option<Scope> {
        self.scopes
            .iter()
            .filter(|s| s.contains(row) && keep(s))
            .min_by_key(|s| (s.end - s.start, std::cmp::Reverse(s.start)))
            .copied()
    }

    /// First line of the next `kind` scope after `row`.
    pub fn next_start(&self, row: usize, kind: ScopeKind) -> Option<usize> {
        self.scopes
            .iter()
            .find(|s| s.kind == kind && s.start > row)
            .map(|s| s.start)
    }

    /// First line of the previous `kind` scope before `row`.
    pub fn prev_start(&self, row: usize, kind: ScopeKind) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .find(|s| s.kind == kind && s.start < row)
            .map(|s| s.start)
    }
}

/// Last line a node has text on (a node ending right after a newline does not
/// reach the following line).
fn last_row(node: Node) -> usize {
    let end = node.end_position();
    if end.column == 0 {
        end.row.saturating_sub(1).max(node.start_position().row)
    } else {
        end.row
    }
}

/// The lines inside a body node: between the braces, or the whole indented
/// block for Python.
fn inner_rows(lang: Lang, body: Node) -> Option<(usize, usize)> {
    let (start, end) = (body.start_position().row, last_row(body));
    match lang {
        Lang::Rust | Lang::JavaScript => (end > start + 1).then(|| (start + 1, end - 1)),
        Lang::Python => Some((start, end)),
    }
}

fn kind_of(lang: Lang, kind: &str) -> Option<ScopeKind> {
    use ScopeKind::*;
    Some(match (lang, kind) {
        (Lang::Rust, "function_item" | "macro_definition") => Function,
        (Lang::Rust, "impl_item" | "trait_item" | "struct_item" | "enum_item" | "mod_item") => Class,
        (
            Lang::Rust,
            "if_expression" | "else_clause" | "for_expression" | "while_expression"
            | "loop_expression" | "match_expression" | "match_arm" | "closure_expression"
            | "unsafe_block" | "async_block",
        ) => Block,
        (Lang::Python, "function_definition") => Function,
        (Lang::Python, "class_definition") => Class,
        (
            Lang::Python,
            "if_statement" | "elif_clause" | "else_clause" | "for_statement" | "while_statement"
            | "try_statement" | "except_clause" | "finally_clause" | "with_statement"
            | "match_statement" | "case_clause",
        ) => Block,
        (
            Lang::JavaScript,
            "function_declaration" | "generator_function_declaration" | "function_expression"
            | "generator_function" | "arrow_function" | "method_definition",
        ) => Function,
        (
            Lang::JavaScript,
            "class_declaration" | "abstract_class_declaration" | "class" | "interface_declaration"
            | "enum_declaration" | "type_alias_declaration" | "internal_module",
        ) => Class,
        (
            Lang::JavaScript,
            "if_statement" | "else_clause" | "for_statement" | "for_in_statement"
            | "while_statement" | "do_statement" | "switch_statement" | "switch_case"
            | "switch_default" | "try_statement" | "catch_clause" | "finally_clause",
        ) => Block,
        _ => return None,
    })
}

fn body_of<'a>(node: Node<'a>) -> Option<Node<'a>> {
    ["body", "consequence", "value"]
        .iter()
        .find_map(|field| node.child_by_field_name(field))
        .or_else(|| {
            let mut cursor = node.walk();
            node.children(&mut cursor)
                .find(|c| {
                    matches!(
                        c.kind(),
                        "block" | "statement_block" | "declaration_list" | "field_declaration_list"
                    )
                })
        })
}

fn collect(lang: Lang, node: Node, decorated: Option<usize>, scopes: &mut Vec<Scope>) {
    let Some(kind) = kind_of(lang, node.kind()) else {
        return;
    };
    // A decorated definition is one scope, decorators included.
    let start = decorated.unwrap_or(node.start_position().row);
    let end = last_row(node);
    let body = body_of(node);
    let mut push = |start: usize, end: usize, kind, inner: Option<(usize, usize)>| {
        if end > start {
            scopes.push(Scope { kind, start, end, inner });
        }
    };
    // A `case` has no braces of its own: its body is everything after the
    // label.
    let inner = match node.kind() {
        "switch_case" | "switch_default" => (end > start).then(|| (start + 1, end)),
        _ => body.and_then(|b| inner_rows(lang, b)),
    };
    push(start, end, kind, inner);

    // The first branch of `if … else` (or `try … except`) is a scope of its
    // own, so each part of the statement can be addressed separately.
    let mut cursor = node.walk();
    let next_clause = node.children(&mut cursor).find(|c| {
        matches!(
            c.kind(),
            "else_clause" | "elif_clause" | "except_clause" | "catch_clause" | "finally_clause"
        )
    });
    if let (Some(clause), Some(body)) = (next_clause, body) {
        let row = clause.start_position().row;
        // `} else {` belongs to the branch it opens.
        let branch_end = last_row(body).min(row.saturating_sub(1));
        push(start, branch_end, ScopeKind::Block, inner_rows(lang, body));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = "\
struct Shop;

impl Shop {
    fn price(qty: u32) -> u32 {
        if qty > 10 {
            let bulk = qty * 9;
            bulk - 5
        } else {
            qty * 10
        }
    }

    fn name() -> &'static str {
        \"shop\"
    }
}
";

    const PYTHON: &str = "\
class Shop:
    @cached
    def price(self, qty):
        if qty > 10:
            bulk = qty * 9
            return bulk - 5
        else:
            return qty * 10

    def name(self):
        return 'shop'
";

    fn rows(scope: Option<Scope>) -> (usize, usize) {
        let s = scope.expect("a scope");
        (s.start, s.end)
    }

    #[test]
    fn updated_outline_equals_a_fresh_one() {
        let mut seed = 11usize;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let snippets = ["{", "}", "\n", "é", "if x {\n y();\n}\n", "fn g() {\n\n}\n", "/*", "\"", "    ", "x"];
        for (source, name) in [(RUST, "a.rs"), (PYTHON, "a.py"), (TYPESCRIPT, "a.ts")] {
            let path = Path::new(name);
            let mut text = source.repeat(3);
            let mut outline = Outline::parse(&text, path).unwrap();
            for round in 0..200 {
                let old = text.clone();
                let at = text.floor_char_boundary(random(text.len() + 1));
                let end = text.floor_char_boundary((at + random(12)).min(text.len()));
                if round % 2 == 0 {
                    text.insert_str(at, snippets[random(snippets.len())]);
                } else {
                    // Undo most of the damage, so the code stays recognizable.
                    text = if round % 6 == 5 { source.repeat(3) } else { [&old[..at], &old[end..]].concat() };
                }
                outline = outline.update(&old, &text, path).unwrap();
                assert_eq!(outline.scopes, Outline::parse(&text, path).unwrap().scopes, "{name} {round}\n{text}");
            }
        }
    }

    #[test]
    fn rust_if_branches_are_separate_scopes() {
        let o = Outline::parse(RUST, Path::new("a.rs")).unwrap();
        // In the `then` branch: from the `if` up to `} else {`.
        assert_eq!(rows(o.innermost(5)), (4, 6));
        // In the `else` branch.
        assert_eq!(rows(o.innermost(8)), (7, 9));
    }

    #[test]
    fn rust_functions_and_types() {
        let o = Outline::parse(RUST, Path::new("a.rs")).unwrap();
        let f = o.find(5, |s| s.kind == ScopeKind::Function).unwrap();
        assert_eq!((f.start, f.end, f.inner), (3, 10, Some((4, 9))));
        assert_eq!(rows(o.find(5, |s| s.kind == ScopeKind::Class)), (2, 15));
        assert_eq!(o.next_start(3, ScopeKind::Function), Some(12));
        assert_eq!(o.prev_start(12, ScopeKind::Function), Some(3));
    }

    #[test]
    fn python_branches_and_decorators() {
        let o = Outline::parse(PYTHON, Path::new("a.py")).unwrap();
        assert_eq!(rows(o.innermost(4)), (3, 5));
        assert_eq!(rows(o.innermost(7)), (6, 7));
        let f = o.find(4, |s| s.kind == ScopeKind::Function).unwrap();
        // Starts at the decorator; the body excludes the `def` line.
        assert_eq!((f.start, f.end, f.inner), (1, 7, Some((3, 7))));
    }

    const TYPESCRIPT: &str = "\
interface Item {
  qty: number;
}

export class Shop {
  price(item: Item): number {
    if (item.qty > 10) {
      const bulk = item.qty * 9;
      return bulk - 5;
    } else {
      return item.qty * 10;
    }
  }
}

const load = async (id: string) => {
  try {
    await get(id);
  } catch (e) {
    log(e);
  }
};

switch (kind) {
  case 1:
    one();
    break;
  default:
    other();
}
";

    #[test]
    fn typescript_classes_methods_and_branches() {
        let o = Outline::parse(TYPESCRIPT, Path::new("a.ts")).unwrap();
        assert_eq!(rows(o.find(1, |s| s.kind == ScopeKind::Class)), (0, 2));
        assert_eq!(rows(o.find(7, |s| s.kind == ScopeKind::Class)), (4, 13));
        let f = o.find(7, |s| s.kind == ScopeKind::Function).unwrap();
        assert_eq!((f.start, f.end, f.inner), (5, 12, Some((6, 11))));
        assert_eq!(rows(o.innermost(7)), (6, 8));
        assert_eq!(rows(o.innermost(10)), (9, 11));
    }

    #[test]
    fn typescript_arrow_functions_try_and_switch() {
        let o = Outline::parse(TYPESCRIPT, Path::new("a.ts")).unwrap();
        assert_eq!(rows(o.find(17, |s| s.kind == ScopeKind::Function)), (15, 21));
        assert_eq!(rows(o.innermost(17)), (16, 17));
        assert_eq!(rows(o.innermost(19)), (18, 20));
        let case = o.innermost(25).unwrap();
        assert_eq!((case.start, case.end, case.inner), (24, 26, Some((25, 26))));
        assert_eq!(rows(o.innermost(28)), (27, 28));
    }

    #[test]
    fn javascript_and_jsx_variants() {
        let js = "function App() {\n  return (\n    <div>\n      {items.map((i) => {\n        return <p>{i}</p>;\n      })}\n    </div>\n  );\n}\n";
        for name in ["a.js", "a.jsx", "a.mjs", "a.cjs", "a.tsx"] {
            let o = Outline::parse(js, Path::new(name)).unwrap();
            assert_eq!(rows(o.innermost(4)), (3, 5), "{name}");
            assert_eq!(rows(o.innermost(1)), (0, 8), "{name}");
        }
    }

    #[test]
    fn other_languages_have_no_outline() {
        assert!(Outline::parse("# hi", Path::new("a.md")).is_none());
        assert!(!is_supported(Path::new("a.txt")));
    }
}
