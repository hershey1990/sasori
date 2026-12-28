//! Syntax highlighting for the native code editor: a syntect-backed
//! `InputHighlighter` adapter and a resolver that maps semantic scopes onto
//! the Sasori dark palette. No parser work runs in the terminal or the shell.

use crate::theme::observed;
use gpui::{Context, FontStyle, FontWeight, HighlightStyle, Hsla, SharedString, Window, rgb};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, InputHighlighterFactory, Rope,
    SharedHighlightStyleResolver,
};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

/// Files larger than this are shown without colors so editing stays responsive.
pub const HIGHLIGHT_MAX_BYTES: usize = 512 * 1024;

static SYNTAX_SET: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

fn shade(value: u32) -> Hsla {
    rgb(value).into()
}

/// The editor token for a file name. Unknown files fall back to `plaintext`.
pub fn language_for_file(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, extension)| extension).unwrap_or("");
    match extension {
        "rs" => "rust",
        "toml" => "toml",
        "json" => "json",
        "md" | "markdown" => "markdown",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "css" | "scss" | "less" => "css",
        "html" | "htm" => "html",
        "xml" | "svg" => "xml",
        "py" => "python",
        "sh" | "bash" | "zsh" => "shell",
        "ps1" => "powershell",
        "yml" | "yaml" => "yaml",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" => "cpp",
        "go" => "go",
        "java" => "java",
        "php" | "phtml" | "php3" | "php4" | "php5" | "php7" | "phps" | "phpt" => "php",
        "vue" => "vue",
        _ => "plaintext",
    }
}

/// Human-facing language labels for the editor header and status bar.
pub fn language_label(language: &str) -> &'static str {
    match language {
        "rust" => "Rust",
        "toml" => "TOML",
        "json" => "JSON",
        "markdown" => "Markdown",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "css" => "CSS",
        "html" => "HTML",
        "xml" => "XML",
        "python" => "Python",
        "shell" => "Shell",
        "powershell" => "PowerShell",
        "yaml" => "YAML",
        "c" => "C",
        "cpp" => "C++",
        "go" => "Go",
        "java" => "Java",
        "php" => "PHP",
        "vue" => "Vue",
        _ => "Plain Text",
    }
}

fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    let extension = match language {
        "rust" => "rs",
        "toml" => "toml",
        "json" => "json",
        "markdown" => "md",
        // Syntect's default bundle lacks TypeScript and PowerShell grammars;
        // their JS/TSX and shell fallbacks still color comments, strings and
        // common tokens instead of dropping to plain text.
        "javascript" | "typescript" => "js",
        "css" => "css",
        "html" => "html",
        "xml" => "xml",
        "python" => "py",
        "shell" | "powershell" => "sh",
        "yaml" => "yaml",
        "c" => "c",
        "cpp" => "cpp",
        "go" => "go",
        "java" => "java",
        "php" => "php",
        _ => return None,
    };
    SYNTAX_SET
        .find_syntax_by_extension(extension)
        .or_else(|| SYNTAX_SET.find_syntax_by_token(language))
}

/// A syntect scope stack produces semantic names; the resolver below owns the
/// actual colors and font styles.
fn semantic_name(scope: Scope) -> Option<&'static str> {
    let scope = scope.build_string();
    let name = if scope.starts_with("comment") {
        "comment"
    } else if scope.starts_with("constant.character.escape") {
        "escape"
    } else if scope.starts_with("string.regexp") {
        "regex"
    } else if scope.starts_with("string") {
        "string"
    } else if scope.starts_with("constant.numeric") {
        "number"
    } else if scope.starts_with("constant.language.boolean") || scope.starts_with("constant.language.json") {
        "boolean"
    } else if scope.starts_with("constant") || scope.starts_with("support.constant") {
        "constant"
    } else if scope.starts_with("keyword.operator") {
        "operator"
    } else if scope.starts_with("keyword") || scope.starts_with("storage") {
        "keyword"
    } else if scope.starts_with("entity.name.function")
        || scope.starts_with("support.function")
        || scope.starts_with("meta.function-call")
    {
        "function"
    } else if scope.starts_with("entity.name.type")
        || scope.starts_with("entity.name.class")
        || scope.starts_with("entity.name.struct")
        || scope.starts_with("entity.name.enum")
        || scope.starts_with("entity.name.trait")
        || scope.starts_with("entity.name.interface")
        || scope.starts_with("entity.other.inherited-class")
        || scope.starts_with("support.type")
        || scope.starts_with("support.class")
    {
        "type"
    } else if scope.starts_with("entity.name.tag") {
        "tag"
    } else if scope.starts_with("entity.other.attribute-name")
        || scope.starts_with("support.type.property-name")
        || scope.starts_with("meta.structure.dictionary.key")
    {
        "property"
    } else if scope.starts_with("entity.name.section") || scope.starts_with("markup.heading") {
        "heading"
    } else if scope.starts_with("variable.parameter") {
        "parameter"
    } else if scope.starts_with("variable") {
        "variable"
    } else if scope.starts_with("punctuation") {
        "punctuation"
    } else if scope.starts_with("invalid") {
        "invalid"
    } else {
        return None;
    };
    Some(name)
}

/// Syntect's default syntaxes wrapped as a `gpui-base` highlighter. It
/// reparses the whole document on edits (bounded by `HIGHLIGHT_MAX_BYTES`).
pub struct SyntectHighlighter {
    language: SharedString,
    syntax: Option<&'static SyntaxReference>,
    highlights: Vec<(Range<usize>, &'static str)>,
    semantic_names: HashMap<Scope, Option<&'static str>>,
}

impl SyntectHighlighter {
    pub fn new(language: &str) -> Option<Self> {
        // Syntect's default bundle has no TOML or Vue grammars. TOML uses a
        // native tokenizer; Vue composes its bundled HTML, JS and CSS grammars.
        if language == "toml" || language == "vue" {
            return Some(Self {
                language: language.to_owned().into(),
                syntax: None,
                highlights: Vec::new(),
                semantic_names: HashMap::new(),
            });
        }
        let syntax = find_syntax(language)?;
        Some(Self {
            language: language.to_owned().into(),
            syntax: Some(syntax),
            highlights: Vec::new(),
            semantic_names: HashMap::new(),
        })
    }

    fn push(&mut self, range: Range<usize>, name: &'static str) {
        if !range.is_empty() {
            self.highlights.push((range, name));
        }
    }

    fn parse_toml(&mut self, text: &str) {
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                offset += raw_line.len();
                continue;
            }
            let bytes = line.as_bytes();
            // Find a comment outside quoted strings.
            let mut comment = None;
            let mut quote = None;
            let mut escaped = false;
            for (index, &byte) in bytes.iter().enumerate() {
                if let Some(active) = quote {
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' && active == b'"' {
                        escaped = true;
                    } else if byte == active {
                        quote = None;
                    }
                } else if byte == b'"' || byte == b'\'' {
                    quote = Some(byte);
                } else if byte == b'#' {
                    comment = Some(index);
                    break;
                }
            }
            let code_end = comment.unwrap_or(bytes.len());
            let code = &line[..code_end];
            let trimmed_start = code.len() - code.trim_start().len();
            let trimmed = code.trim_start();
            if let Some(inner) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                // Table / array-of-tables header.
                let inner_start = trimmed_start + 1;
                let inner_trimmed = inner.trim();
                let lead = inner.len() - inner.trim_start().len();
                self.push(offset + trimmed_start..offset + trimmed_start + 1, "punctuation");
                self.push(offset + inner_start + lead..offset + inner_start + lead + inner_trimmed.len(), "type");
                self.push(offset + code_end - 1..offset + code_end, "punctuation");
            } else if let Some(equals) = find_toml_equals(code) {
                let key = code[..equals].trim();
                let key_start = code[..equals].find(key).unwrap_or(0);
                if !key.is_empty() {
                    self.push(offset + key_start..offset + key_start + key.len(), "property");
                }
                self.push(offset + equals..offset + equals + 1, "operator");
                self.toml_tokens(offset + equals + 1, &code[equals + 1..]);
            } else {
                self.toml_tokens(offset + trimmed_start, trimmed);
            }
            if let Some(comment_start) = comment {
                self.push(offset + comment_start..offset + bytes.len(), "comment");
            }
            offset += raw_line.len();
        }
    }

    fn toml_tokens(&mut self, base: usize, text: &str) {
        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte == b' ' || byte == b'\t' {
                index += 1;
                continue;
            }
            if byte == b'"' || byte == b'\'' {
                let quote = byte;
                let start = index;
                index += 1;
                let mut escaped = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    index += 1;
                    if escaped {
                        escaped = false;
                    } else if current == b'\\' && quote == b'"' {
                        escaped = true;
                    } else if current == quote {
                        break;
                    }
                }
                self.push(base + start..base + index, "string");
                continue;
            }
            if matches!(byte, b'[' | b']' | b'{' | b'}' | b',' | b'.') {
                self.push(base + index..base + index + 1, "punctuation");
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len()
                && !matches!(bytes[index], b' ' | b'\t' | b'[' | b']' | b'{' | b'}' | b',' | b'"' | b'\'')
            {
                index += 1;
            }
            let token = &text[start..index];
            if token.is_empty() {
                index += 1;
                continue;
            }
            let name = if matches!(token, "true" | "false") {
                "boolean"
            } else if token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                "number"
            } else {
                "constant"
            };
            self.push(base + start..base + index, name);
        }
    }

    fn push_highlight(&mut self, range: Range<usize>, scopes: &ScopeStack) {
        if range.is_empty() {
            return;
        }
        for scope in &scopes.scopes {
            if !self.semantic_names.contains_key(scope) {
                self.semantic_names.insert(*scope, semantic_name(*scope));
            }
        }
        // JSON object keys are scopes nested inside a dictionary-key scope.
        // Prefer the key color over the inner string scope so keys stand apart
        // from string values.
        let property = scopes
            .scopes
            .iter()
            .any(|scope| self.semantic_names.get(scope).and_then(|name| *name) == Some("property"));
        let name = if property {
            Some("property")
        } else {
            scopes
                .scopes
                .iter()
                .rev()
                .find_map(|scope| self.semantic_names.get(scope).and_then(|name| *name))
        };
        if let Some(name) = name {
            self.highlights.push((range, name));
        }
    }

    fn parse_slice(&mut self, syntax: &'static SyntaxReference, text: &str, base: usize) {
        let mut parser = ParseState::new(syntax);
        let mut scopes = ScopeStack::new();
        let mut offset = 0;
        for line in LinesWithEndings::from(text) {
            if let Ok(operations) = parser.parse_line(line, &SYNTAX_SET) {
                let mut cursor = 0;
                for (index, operation) in operations {
                    self.push_highlight(base + offset + cursor..base + offset + index, &scopes);
                    let _ = scopes.apply(&operation);
                    cursor = index;
                }
                self.push_highlight(base + offset + cursor..base + offset + line.len(), &scopes);
            }
            offset += line.len();
        }
    }

    fn push_tag(&mut self, start: usize, tag: &str, closing: bool) {
        let bytes = tag.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte == b'<' || byte == b'>' || byte == b'/' {
                self.push(start + index..start + index + 1, "punctuation");
                index += 1;
            } else if byte == b'=' {
                self.push(start + index..start + index + 1, "operator");
                index += 1;
            } else if byte == b'"' || byte == b'\'' {
                let quote = byte;
                let string_start = index;
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == quote {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                self.push(start + string_start..start + index.min(bytes.len()), "string");
            } else if byte.is_ascii_alphabetic() || byte == b'_' || byte == b':' || byte == b'@' || byte == b'#' {
                let word_start = index;
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric()
                        || matches!(bytes[index], b'-' | b'_' | b':' | b'.' | b'@' | b'#'))
                {
                    index += 1;
                }
                let is_tag_name = bytes[word_start..index].iter().any(|byte| byte.is_ascii_alphabetic())
                    && tag[..word_start].trim().trim_start_matches(['<', '/']).is_empty();
                let name = if is_tag_name && !closing { "tag" } else if is_tag_name { "tag" } else { "attribute" };
                self.push(start + word_start..start + index, name);
            } else {
                index += 1;
            }
        }
    }

    fn parse_vue(&mut self, text: &str) {
        let lower = text.to_ascii_lowercase();
        let mut cursor = 0usize;
        while cursor < text.len() {
            let Some(relative) = lower[cursor..].find('<') else { break };
            let open = cursor + relative;
            let after = &lower[open..];
            let tag = if after.starts_with("<template") {
                "template"
            } else if after.starts_with("<script") {
                "script"
            } else if after.starts_with("<style") {
                "style"
            } else {
                cursor = open + 1;
                continue;
            };
            let name_end = open + 1 + tag.len();
            if name_end < text.len() && !matches!(text.as_bytes()[name_end], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/') {
                cursor = open + 1;
                continue;
            }
            let Some(gt) = lower[name_end..].find('>') else { break };
            let open_end = name_end + gt + 1;
            let open_tag = &text[open..open_end];
            let lower_tag = open_tag.to_ascii_lowercase();
            self.push_tag(open, open_tag, false);
            let content_start = open_end;
            let mut depth = 1usize;
            let mut scan = open_end;
            let mut close_start = None;
            while scan < lower.len() {
                let next_open = if tag == "template" { find_vue_tag(&lower, scan, "<template") } else { None };
                let next_close = find_vue_tag(&lower, scan, &format!("</{tag}"));
                match (next_open, next_close) {
                    (Some(inner), Some(close)) if inner < close => {
                        depth += 1;
                        scan = inner + 1;
                    }
                    (Some(inner), None) => {
                        depth += 1;
                        scan = inner + 1;
                    }
                    (_, Some(close)) => {
                        depth -= 1;
                        if depth == 0 {
                            close_start = Some(close);
                            break;
                        }
                        scan = close + 1;
                    }
                    _ => break,
                }
            }
            let Some(close_start) = close_start else { break };
            let Some(close_gt) = lower[close_start..].find('>') else { break };
            let close_end = close_start + close_gt + 1;
            let language = if tag == "script" {
                if lower_tag.contains("lang=\"ts") || lower_tag.contains("lang='ts") || lower_tag.contains("lang=ts") {
                    "typescript"
                } else {
                    "javascript"
                }
            } else if tag == "style" {
                "css"
            } else {
                "html"
            };
            if let Some(syntax) = find_syntax(language) {
                self.parse_slice(syntax, &text[content_start..close_start], content_start);
            }
            self.push_tag(close_start, &text[close_start..close_end], true);
            cursor = close_end;
        }
    }

    fn parse_text(&mut self, text: &str) {
        self.highlights.clear();
        if text.len() > HIGHLIGHT_MAX_BYTES {
            return;
        }
        match self.language.as_ref() {
            "toml" => self.parse_toml(text),
            "vue" => self.parse_vue(text),
            _ => {
                if let Some(syntax) = self.syntax {
                    self.parse_slice(syntax, text, 0);
                }
            }
        }
    }
}

fn find_vue_tag(lower: &str, start: usize, pattern: &str) -> Option<usize> {
    let mut search = start;
    while let Some(relative) = lower[search..].find(pattern) {
        let index = search + relative;
        let end = index + pattern.len();
        if end >= lower.len() || matches!(lower.as_bytes()[end], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/') {
            return Some(index);
        }
        search = index + 1;
    }
    None
}

fn resolve_styles(
    highlights: &[(Range<usize>, &'static str)],
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let first = highlights.partition_point(|(highlight, _)| highlight.end <= range.start);
    let mut runs = Vec::new();
    let mut cursor = range.start;
    for (highlight_range, name) in &highlights[first..] {
        if highlight_range.start >= range.end {
            break;
        }
        let start = highlight_range.start.max(range.start);
        let end = highlight_range.end.min(range.end);
        if start >= end || end <= cursor {
            continue;
        }
        if cursor < start {
            runs.push((cursor..start, HighlightStyle::default()));
        }
        runs.push((start..end, resolver.style(name).unwrap_or_default()));
        cursor = end;
    }
    if cursor < range.end {
        runs.push((cursor..range.end, HighlightStyle::default()));
    }
    runs
}

impl InputHighlighter for SyntectHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.parse_text(&text.to_string());
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, text)) = edits.last() {
            self.update(None, text, folding, window, cx);
        }
    }

    fn styles(&self, range: &Range<usize>, resolver: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        resolve_styles(&self.highlights, range, resolver)
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }

    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

fn find_toml_equals(code: &str) -> Option<usize> {
    let bytes = code.as_bytes();
    let mut quote = None;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().enumerate() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if byte == b'\\' && active == b'"' {
                escaped = true;
            } else if byte == active {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'=' {
            return Some(index);
        }
    }
    None
}

#[derive(Default)]
pub struct SasoriHighlightStyles;

impl SasoriHighlightStyles {
    fn token(name: &str) -> (u32, Option<FontWeight>, bool) {
        match name {
            "comment" => (observed::SYNTAX_COMMENT, None, true),
            "string" => (observed::SYNTAX_STRING, None, false),
            "escape" | "regex" => (observed::SYNTAX_ESCAPE, None, false),
            "number" => (observed::SYNTAX_NUMBER, None, false),
            "boolean" => (observed::SYNTAX_NUMBER, Some(FontWeight::MEDIUM), false),
            "keyword" => (observed::SYNTAX_KEYWORD, Some(FontWeight::MEDIUM), false),
            "function" => (observed::SYNTAX_FUNCTION, None, false),
            "type" => (observed::SYNTAX_TYPE, None, false),
            "constant" => (observed::SYNTAX_CONSTANT, None, false),
            "variable" | "parameter" => (observed::SYNTAX_VARIABLE, None, false),
            "property" => (observed::SYNTAX_FUNCTION, None, false),
            "operator" => (observed::SYNTAX_OPERATOR, None, false),
            "punctuation" => (observed::SYNTAX_PUNCTUATION, None, false),
            "attribute" => (observed::SYNTAX_ATTRIBUTE, None, false),
            "tag" => (observed::SYNTAX_TAG, None, false),
            "heading" => (observed::SYNTAX_HEADING, Some(FontWeight::BOLD), false),
            "invalid" => (observed::SYNTAX_INVALID, None, false),
            _ => (observed::FILES_TREE_TEXT, None, false),
        }
    }
}

impl HighlightStyleResolver for SasoriHighlightStyles {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let (value, weight, italic) = Self::token(name);
        Some(HighlightStyle {
            color: Some(shade(value)),
            font_weight: weight,
            font_style: italic.then_some(FontStyle::Italic),
            ..Default::default()
        })
    }
}

pub fn highlighter_factory() -> InputHighlighterFactory {
    Rc::new(|language| SyntectHighlighter::new(language).map(|highlighter| Box::new(highlighter) as Box<dyn InputHighlighter>))
}

pub fn highlight_styles() -> SharedHighlightStyleResolver {
    Arc::new(SasoriHighlightStyles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tokens_cover_the_supported_extensions() {
        assert_eq!(language_for_file("src/main.rs"), "rust");
        assert_eq!(language_for_file("Cargo.toml"), "toml");
        assert_eq!(language_for_file("app.tsx"), "typescript");
        assert_eq!(language_for_file("README.md"), "markdown");
        assert_eq!(language_for_file("notes.unknown"), "plaintext");
        assert_eq!(language_label("rust"), "Rust");
        assert_eq!(language_label("plaintext"), "Plain Text");
        for language in [
            "rust",
            "toml",
            "json",
            "markdown",
            "javascript",
            "typescript",
            "css",
            "html",
            "xml",
            "python",
            "shell",
            "powershell",
            "yaml",
            "c",
            "cpp",
            "go",
            "java",
            "php",
            "vue",
        ] {
            assert!(SyntectHighlighter::new(language).is_some(), "{language} has a syntax definition");
        }
        assert_eq!(language_for_file("App.vue"), "vue");
        assert_eq!(language_label("vue"), "Vue");
        assert_eq!(language_for_file("index.php"), "php");
        assert_eq!(language_label("php"), "PHP");
        assert!(SyntectHighlighter::new("plaintext").is_none());
    }

    #[test]
    fn json_and_php_highlight_their_common_tokens() {
        let mut json = SyntectHighlighter::new("json").unwrap();
        json.parse_text("{\"name\": \"sasori\", \"lines\": 42, \"ok\": true}\n");
        let names: Vec<&str> = json.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"string"), "json strings: {names:?}");
        assert!(names.contains(&"number"), "json numbers: {names:?}");
        assert!(names.contains(&"boolean"), "json booleans: {names:?}");
        assert!(names.contains(&"property"), "json keys use the property color: {names:?}");

        let mut php = SyntectHighlighter::new("php").unwrap();
        php.parse_text("<?php\n// note\nfunction greet($name) { return \"hi \" . $name; }\n?>\n");
        let names: Vec<&str> = php.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "php comments: {names:?}");
        assert!(names.contains(&"keyword"), "php keywords: {names:?}");
        assert!(names.contains(&"function"), "php functions: {names:?}");
        assert!(names.contains(&"variable"), "php variables: {names:?}");
        assert!(names.contains(&"string"), "php strings: {names:?}");
    }

    #[test]
    fn rust_scopes_map_to_semantic_highlight_names() {
        let mut highlighter = SyntectHighlighter::new("rust").unwrap();
        highlighter.parse_text("// comment\nfn main() { let text = \"hi\"; let value = 42; }\n");
        let names: Vec<&str> = highlighter.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "{names:?}");
        assert!(names.contains(&"keyword"), "{names:?}");
        assert!(names.contains(&"function"), "{names:?}");
        assert!(names.contains(&"string"), "{names:?}");
        assert!(names.contains(&"number"), "{names:?}");
    }

    #[test]
    fn resolver_colors_comments_keywords_and_strings() {
        let styles = SasoriHighlightStyles;
        let comment = styles.style("comment").unwrap();
        let keyword = styles.style("keyword").unwrap();
        let string = styles.style("string").unwrap();
        assert_eq!(comment.font_style, Some(FontStyle::Italic));
        assert_ne!(comment.color, keyword.color);
        assert_ne!(keyword.color, string.color);
        assert_eq!(keyword.color, Some(shade(observed::SYNTAX_KEYWORD)));
        assert!(string.color.is_some());
    }

    #[test]
    fn toml_uses_the_native_tokenizer() {
        let mut highlighter = SyntectHighlighter::new("toml").unwrap();
        highlighter.parse_text("[package]\nname = \"sasori\" # app\nversion = \"0.1.0\"\nedition = 2024\n[dependencies]\nignore = \"0.4\"\n");
        let names: Vec<&str> = highlighter.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "{names:?}");
        assert!(names.contains(&"string"), "{names:?}");
        assert!(names.contains(&"number"), "{names:?}");
        assert!(names.contains(&"property"), "{names:?}");
        assert!(names.contains(&"type"), "{names:?}");
        assert!(highlighter.highlights.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start), "highlights stay ordered and non-overlapping");
    }

    #[test]
    fn vue_sfc_composes_template_script_and_style_grammars() {
        let mut vue = SyntectHighlighter::new("vue").unwrap();
        vue.parse_text(
            "<template>\n  <button :class=\"active\" @click=\"toggle\">{{ label }}</button>\n</template>\n<script setup lang=\"ts\">\n// state\nconst label = ref(\"hi\");\n</script>\n<style scoped>\n.button { color: #f00; }\n</style>\n",
        );
        let names: Vec<&str> = vue.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"tag"), "template/script/style tags: {names:?}");
        assert!(names.contains(&"attribute"), "vue attributes: {names:?}");
        assert!(names.contains(&"comment"), "script comments: {names:?}");
        assert!(names.contains(&"keyword"), "script keywords: {names:?}");
        assert!(names.iter().filter(|name| **name == "string").count() >= 2, "script and attribute strings: {names:?}");
        assert!(names.contains(&"number") || names.contains(&"constant"), "style value color: {names:?}");
        assert!(vue.highlights.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start), "ranges stay ordered without overlap");
        let text = "<template><div>{{ msg }}</div></template>";
        let mut only = SyntectHighlighter::new("vue").unwrap();
        only.parse_text(text);
        assert!(only.highlights.iter().any(|(range, _)| range.start > 0));
    }

    #[test]
    fn large_files_skip_parsing() {
        let mut highlighter = SyntectHighlighter::new("rust").unwrap();
        let text = "let value = 1;\n".repeat(HIGHLIGHT_MAX_BYTES / 10);
        assert!(text.len() > HIGHLIGHT_MAX_BYTES);
        highlighter.parse_text(&text);
        assert!(highlighter.highlights.is_empty(), "large files stay plain text");
    }
}
