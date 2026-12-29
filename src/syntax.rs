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
    let file_name = lower.rsplit(['/', '\\']).next().unwrap_or(lower.as_str());
    if file_name == ".env" || file_name == "env" || file_name.starts_with(".env.") {
        return "dotenv";
    }
    if file_name == "dockerfile" || file_name.starts_with("dockerfile.") || file_name.ends_with(".dockerfile") {
        return "dockerfile";
    }
    if matches!(file_name, "makefile" | "gnumakefile" | "ocamlmakefile") {
        return "makefile";
    }
    let extension = file_name.rsplit_once('.').map(|(_, extension)| extension).unwrap_or("");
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
        "env" => "dotenv",
        "htaccess" => "apache",
        "ini" | "editorconfig" | "gitconfig" | "gitmodules" | "npmrc" => "ini",
        "cfg" | "conf" | "cnf" => "config",
        "properties" => "properties",
        "gitignore" | "dockerignore" | "npmignore" | "eslintignore" | "prettierignore" | "gitattributes" => "ignore",
        "mk" => "makefile",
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
        "dotenv" => "Dotenv",
        "apache" => "Apache",
        "ini" => "INI",
        "config" => "Config",
        "properties" => "Properties",
        "dockerfile" => "Dockerfile",
        "makefile" => "Makefile",
        "ignore" => "Ignore",
        _ => "Plain Text",
    }
}

fn find_syntax(language: &str) -> Option<&'static SyntaxReference> {
    if language == "makefile" {
        return SYNTAX_SET
            .find_syntax_by_token("Makefile")
            .or_else(|| SYNTAX_SET.find_syntax_by_extension("mk"));
    }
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
        // Syntect's default bundle has no TOML, Vue, dotenv, Apache, INI/config,
        // Dockerfile or ignore-file grammars. TOML and the config formats use
        // native tokenizers; Vue composes its bundled HTML, JS and CSS grammars.
        if matches!(
            language,
            "toml" | "vue" | "dotenv" | "apache" | "ini" | "config" | "properties" | "dockerfile" | "ignore"
        ) {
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

    fn push_value_tokens(&mut self, base: usize, text: &str) {
        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte.is_ascii_whitespace() {
                index += 1;
                continue;
            }
            if matches!(byte, b'"' | b'\'') {
                let quote = byte;
                let start = index;
                index += 1;
                let mut escaped = false;
                while index < bytes.len() {
                    let current = bytes[index];
                    if escaped {
                        escaped = false;
                    } else if current == b'\\' && quote == b'"' {
                        escaped = true;
                    } else if current == quote {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                if quote == b'"' {
                    let inner_start = start + 1;
                    let inner_end = if index > start + 1 && bytes[index - 1] == b'"' { index - 1 } else { index };
                    let mut cursor = inner_start;
                    let mut scan = inner_start;
                    self.push(base + start..base + inner_start, "string");
                    while scan < inner_end {
                        let current = bytes[scan];
                        if current == b'\\' {
                            scan += 2;
                            continue;
                        }
                        if current == b'$' || (current == b'%' && bytes.get(scan + 1) == Some(&b'{')) {
                            let var_start = scan;
                            let mut var_end = scan + 1;
                            if var_end < inner_end && bytes[var_end] == b'{' {
                                while var_end < inner_end && bytes[var_end] != b'}' {
                                    var_end += 1;
                                }
                                if var_end < inner_end {
                                    var_end += 1;
                                }
                            } else {
                                while var_end < inner_end
                                    && (bytes[var_end].is_ascii_alphanumeric() || bytes[var_end] == b'_')
                                {
                                    var_end += 1;
                                }
                            }
                            if var_end > var_start + 1 {
                                if cursor < var_start {
                                    self.push(base + cursor..base + var_start, "string");
                                }
                                self.push(base + var_start..base + var_end, "escape");
                                cursor = var_end;
                                scan = var_end;
                                continue;
                            }
                        }
                        scan += 1;
                    }
                    if cursor < inner_end {
                        self.push(base + cursor..base + inner_end, "string");
                    }
                    self.push(base + inner_end..base + index, "string");
                } else {
                    self.push(base + start..base + index, "string");
                }
                continue;
            }
            if byte == b'$' || (byte == b'%' && bytes.get(index + 1) == Some(&b'{')) {
                let start = index;
                index += 1;
                if index < bytes.len() && bytes[index] == b'{' {
                    while index < bytes.len() && bytes[index] != b'}' {
                        index += 1;
                    }
                    if index < bytes.len() {
                        index += 1;
                    }
                } else {
                    while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
                        index += 1;
                    }
                }
                if index > start + 1 {
                    self.push(base + start..base + index, "escape");
                    continue;
                }
                index = start;
            }
            if matches!(byte, b'[' | b']' | b'{' | b'}' | b'(' | b')' | b';' | b',') {
                self.push(base + index..base + index + 1, "punctuation");
                index += 1;
                continue;
            }
            if byte == b'=' {
                self.push(base + index..base + index + 1, "operator");
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len() {
                let current = bytes[index];
                if current.is_ascii_whitespace()
                    || matches!(
                        current,
                        b'"' | b'\'' | b'$' | b'[' | b']' | b'{' | b'}' | b'(' | b')' | b';' | b',' | b'='
                    )
                    || (current == b'%' && bytes.get(index + 1) == Some(&b'{'))
                {
                    break;
                }
                index += 1;
            }
            if index == start {
                index += 1;
                continue;
            }
            let token = &text[start..index];
            let name = classify_config_token(token);
            self.push(base + start..base + index, name);
        }
    }

    fn parse_dotenv(&mut self, text: &str) {
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let comment = find_comment_start(line, &[b'#'], true);
            let code_end = comment.unwrap_or(line.len());
            let code = &line[..code_end];
            let mut start = code.len() - code.trim_start().len();
            if start < code.len() {
                let trimmed = &line[start..code_end];
                if let Some(rest) = trimmed.strip_prefix("export")
                    && rest.as_bytes().first().is_some_and(|byte| byte.is_ascii_whitespace())
                {
                    self.push(offset + start..offset + start + 6, "keyword");
                    start += 6;
                    while start < code_end && line.as_bytes()[start].is_ascii_whitespace() {
                        start += 1;
                    }
                }
                if let Some(equals) = find_unquoted_char(&line[start..code_end], b'=') {
                    let equals = start + equals;
                    let key = line[start..equals].trim_end();
                    if !key.is_empty() {
                        self.push(offset + start..offset + start + key.len(), "property");
                    }
                    self.push(offset + equals..offset + equals + 1, "operator");
                    self.push_value_tokens(offset + equals + 1, &line[equals + 1..code_end]);
                } else {
                    self.push_value_tokens(offset + start, &line[start..code_end]);
                }
            }
            if let Some(comment) = comment {
                self.push(offset + comment..offset + line.len(), "comment");
            }
            offset += raw_line.len();
        }
    }

    fn parse_apache(&mut self, text: &str) {
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let comment = find_comment_start(line, &[b'#'], true);
            let code_end = comment.unwrap_or(line.len());
            let start = line[..code_end].len() - line[..code_end].trim_start().len();
            if start < code_end {
                if line.as_bytes()[start] == b'<' {
                    if let Some(gt) = find_unquoted_char(&line[start..code_end], b'>') {
                        let gt = start + gt;
                        let closing = line.as_bytes().get(start + 1) == Some(&b'/');
                        let open_end = start + if closing { 2 } else { 1 };
                        self.push(offset + start..offset + open_end, "punctuation");
                        let mut name_end = open_end;
                        while name_end < gt && !line.as_bytes()[name_end].is_ascii_whitespace() {
                            name_end += 1;
                        }
                        if name_end > open_end {
                            self.push(offset + open_end..offset + name_end, "tag");
                        }
                        if name_end < gt {
                            self.push_value_tokens(offset + name_end, &line[name_end..gt]);
                        }
                        self.push(offset + gt..offset + gt + 1, "punctuation");
                    } else {
                        self.push_apache_directive(offset, line, start, code_end);
                    }
                } else {
                    self.push_apache_directive(offset, line, start, code_end);
                }
            }
            if let Some(comment) = comment {
                self.push(offset + comment..offset + line.len(), "comment");
            }
            offset += raw_line.len();
        }
    }

    fn push_apache_directive(&mut self, offset: usize, line: &str, start: usize, code_end: usize) {
        let mut word_end = start;
        while word_end < code_end && !line.as_bytes()[word_end].is_ascii_whitespace() {
            word_end += 1;
        }
        if word_end > start {
            self.push(offset + start..offset + word_end, "keyword");
        }
        self.push_value_tokens(offset + word_end, &line[word_end..code_end]);
    }

    fn parse_config(&mut self, text: &str) {
        let language = self.language.as_ref();
        let properties = language == "properties";
        let markers: &[u8] = if properties {
            &[b'#', b';', b'!']
        } else if language == "ini" {
            &[b'#', b';']
        } else {
            &[b'#']
        };
        let allow_spaced_equal = properties || language == "ini";
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let comment = find_comment_start(line, markers, true);
            let code_end = comment.unwrap_or(line.len());
            let start = line[..code_end].len() - line[..code_end].trim_start().len();
            if start < code_end {
                let bytes = line.as_bytes();
                if bytes[start] == b'[' {
                    if let Some(close) = line[start..code_end].find(']') {
                        let close = start + close;
                        let inner = &line[start + 1..close];
                        let inner_trimmed = inner.trim();
                        self.push(offset + start..offset + start + 1, "punctuation");
                        if !inner_trimmed.is_empty() {
                            let lead = inner.find(inner_trimmed).unwrap_or(0);
                            let inner_start = start + 1 + lead;
                            self.push(offset + inner_start..offset + inner_start + inner_trimmed.len(), "type");
                        }
                        self.push(offset + close..offset + close + 1, "punctuation");
                        if close + 1 < code_end {
                            self.push_value_tokens(offset + close + 1, &line[close + 1..code_end]);
                        }
                    }
                } else if let Some(separator) = find_config_separator(&line[start..code_end], allow_spaced_equal) {
                    let separator = start + separator;
                    let key = line[start..separator].trim_end();
                    if !key.is_empty() {
                        self.push(offset + start..offset + start + key.len(), "property");
                    }
                    self.push(offset + separator..offset + separator + 1, "operator");
                    self.push_value_tokens(offset + separator + 1, &line[separator + 1..code_end]);
                } else {
                    let mut word_end = start;
                    while word_end < code_end
                        && !bytes[word_end].is_ascii_whitespace()
                        && !matches!(bytes[word_end], b'(' | b')' | b'[' | b']' | b'{' | b'}' | b';')
                    {
                        word_end += 1;
                    }
                    if word_end > start {
                        self.push(offset + start..offset + word_end, "keyword");
                    }
                    self.push_value_tokens(offset + word_end, &line[word_end..code_end]);
                }
            }
            if let Some(comment) = comment {
                self.push(offset + comment..offset + line.len(), "comment");
            }
            offset += raw_line.len();
        }
    }

    fn parse_dockerfile(&mut self, text: &str) {
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let start = line.len() - line.trim_start().len();
            if start < line.len() {
                let bytes = line.as_bytes();
                if bytes[start] == b'#' {
                    self.push(offset + start..offset + line.len(), "comment");
                } else {
                    let mut word_end = start;
                    while word_end < line.len() && !bytes[word_end].is_ascii_whitespace() {
                        word_end += 1;
                    }
                    let word = &line[start..word_end];
                    if is_docker_instruction(word) {
                        self.push(offset + start..offset + word_end, "keyword");
                        self.push_value_tokens(offset + word_end, &line[word_end..]);
                    } else {
                        self.push_value_tokens(offset + start, &line[start..]);
                    }
                }
            }
            offset += raw_line.len();
        }
    }

    fn parse_ignore(&mut self, text: &str) {
        let mut offset = 0usize;
        for raw_line in LinesWithEndings::from(text) {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let start = line.len() - line.trim_start().len();
            if start < line.len() {
                let bytes = line.as_bytes();
                if bytes[start] == b'#' {
                    self.push(offset + start..offset + line.len(), "comment");
                } else {
                    let mut index = start;
                    if bytes[index] == b'!' {
                        self.push(offset + index..offset + index + 1, "operator");
                        index += 1;
                    }
                    while index < line.len() {
                        if matches!(bytes[index], b'*' | b'?') {
                            let run_start = index;
                            while index < line.len() && matches!(bytes[index], b'*' | b'?') {
                                index += 1;
                            }
                            self.push(offset + run_start..offset + index, "operator");
                        } else {
                            index += 1;
                        }
                    }
                }
            }
            offset += raw_line.len();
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
            "dotenv" => self.parse_dotenv(text),
            "apache" => self.parse_apache(text),
            "ini" | "config" | "properties" => self.parse_config(text),
            "dockerfile" => self.parse_dockerfile(text),
            "ignore" => self.parse_ignore(text),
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

fn find_unquoted_char(text: &str, needle: u8) -> Option<usize> {
    let bytes = text.as_bytes();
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
        } else if byte == needle {
            return Some(index);
        }
    }
    None
}

fn find_comment_start(line: &str, markers: &[u8], require_boundary: bool) -> Option<usize> {
    let bytes = line.as_bytes();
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
        } else if markers.contains(&byte) {
            if !require_boundary || index == 0 || bytes[index - 1].is_ascii_whitespace() {
                return Some(index);
            }
        }
    }
    None
}

fn find_config_separator(text: &str, allow_spaced_equal: bool) -> Option<usize> {
    let bytes = text.as_bytes();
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
            if allow_spaced_equal || !bytes[..index].iter().any(|b| b.is_ascii_whitespace()) {
                return Some(index);
            }
        } else if byte == b':' && !bytes[..index].iter().any(|b| b.is_ascii_whitespace()) {
            return Some(index);
        }
    }
    None
}

fn classify_config_token(token: &str) -> &'static str {
    let lower = token.to_ascii_lowercase();
    if matches!(lower.as_str(), "true" | "false" | "yes" | "no" | "on" | "off") {
        "boolean"
    } else if token.parse::<f64>().is_ok() {
        "number"
    } else {
        "constant"
    }
}

fn is_docker_instruction(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "ADD"
            | "ARG"
            | "CMD"
            | "COPY"
            | "ENTRYPOINT"
            | "ENV"
            | "EXPOSE"
            | "FROM"
            | "HEALTHCHECK"
            | "LABEL"
            | "MAINTAINER"
            | "ONBUILD"
            | "RUN"
            | "SHELL"
            | "STOPSIGNAL"
            | "USER"
            | "VOLUME"
            | "WORKDIR"
    )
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
            "dotenv",
            "apache",
            "ini",
            "config",
            "properties",
            "dockerfile",
            "makefile",
            "ignore",
        ] {
            assert!(SyntectHighlighter::new(language).is_some(), "{language} has a syntax definition");
        }
        assert_eq!(language_for_file("App.vue"), "vue");
        assert_eq!(language_label("vue"), "Vue");
        assert_eq!(language_for_file("index.php"), "php");
        assert_eq!(language_label("php"), "PHP");
        assert_eq!(language_for_file(".env"), "dotenv");
        assert_eq!(language_for_file(".env.local"), "dotenv");
        assert_eq!(language_for_file("/repo/.env.production"), "dotenv");
        assert_eq!(language_for_file("prod.env"), "dotenv");
        assert_eq!(language_for_file("docker-compose.yml"), "yaml");
        assert_eq!(language_for_file("config.yaml"), "yaml");
        assert_eq!(language_for_file(".htaccess"), "apache");
        assert_eq!(language_for_file("app.ini"), "ini");
        assert_eq!(language_for_file(".editorconfig"), "ini");
        assert_eq!(language_for_file(".gitconfig"), "ini");
        assert_eq!(language_for_file(".npmrc"), "ini");
        assert_eq!(language_for_file("settings.cfg"), "config");
        assert_eq!(language_for_file("nginx.conf"), "config");
        assert_eq!(language_for_file("app.properties"), "properties");
        assert_eq!(language_for_file("Dockerfile"), "dockerfile");
        assert_eq!(language_for_file("Dockerfile.dev"), "dockerfile");
        assert_eq!(language_for_file("Makefile"), "makefile");
        assert_eq!(language_for_file(".gitignore"), "ignore");
        assert_eq!(language_for_file(".dockerignore"), "ignore");
        assert_eq!(language_label("dotenv"), "Dotenv");
        assert_eq!(language_label("apache"), "Apache");
        assert_eq!(language_label("yaml"), "YAML");
        assert_eq!(language_label("dockerfile"), "Dockerfile");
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
    fn dotenv_highlights_keys_values_and_comments() {
        let mut highlighter = SyntectHighlighter::new("dotenv").unwrap();
        highlighter.parse_text(
            "# local env\nexport API_URL=\"https://example.com/$HOST\"\nPORT=3000\nDEBUG=true\nNAME='sasori'\n",
        );
        let names: Vec<&str> = highlighter.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "comments: {names:?}");
        assert!(names.contains(&"keyword"), "export keyword: {names:?}");
        assert!(names.contains(&"property"), "keys: {names:?}");
        assert!(names.contains(&"operator"), "equals signs: {names:?}");
        assert!(names.contains(&"string"), "quoted values: {names:?}");
        assert!(names.contains(&"number"), "numeric values: {names:?}");
        assert!(names.contains(&"boolean"), "boolean values: {names:?}");
        assert!(names.contains(&"escape"), "variable references: {names:?}");
        assert!(
            highlighter.highlights.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start),
            "highlights stay ordered and non-overlapping"
        );
    }

    #[test]
    fn yaml_highlights_keys_values_and_comments() {
        for language in ["yaml", language_for_file("docker-compose.yml")] {
            let mut highlighter = SyntectHighlighter::new(language).unwrap();
            highlighter.parse_text("services:\n  web:\n    image: \"nginx:latest\"\n    ports: 8080\n# note\n");
            let names: Vec<&str> = highlighter.highlights.iter().map(|(_, name)| *name).collect();
            assert!(names.contains(&"comment"), "yaml comments: {names:?}");
            assert!(names.contains(&"string"), "yaml strings: {names:?}");
            assert!(names.contains(&"number"), "yaml numbers: {names:?}");
            assert!(!highlighter.highlights.is_empty(), "yaml has visible tokens");
        }
    }

    #[test]
    fn apache_highlights_directives_blocks_and_quotes() {
        let mut highlighter = SyntectHighlighter::new("apache").unwrap();
        highlighter.parse_text(
            "# rewrite rules\nRewriteEngine On\nRewriteCond %{REQUEST_FILENAME} !-f\nRewriteRule ^(.*)$ index.php [L,QSA]\n<IfModule mod_headers.c>\nHeader set X-Test \"value\"\n</IfModule>\n",
        );
        let names: Vec<&str> = highlighter.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "apache comments: {names:?}");
        assert!(names.contains(&"keyword"), "apache directives: {names:?}");
        assert!(names.contains(&"tag"), "apache blocks: {names:?}");
        assert!(names.contains(&"string"), "apache quoted strings: {names:?}");
        assert!(names.contains(&"escape"), "apache variables: {names:?}");
        assert!(
            highlighter.highlights.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start),
            "highlights stay ordered and non-overlapping"
        );
    }

    #[test]
    fn ini_config_and_properties_highlight_sections_and_pairs() {
        let mut ini = SyntectHighlighter::new("ini").unwrap();
        ini.parse_text("[core]\neditor = \"sasori\"\nwidth=1280\ntabs = false\n; note\n");
        let names: Vec<&str> = ini.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"type"), "section names: {names:?}");
        assert!(names.contains(&"property"), "keys: {names:?}");
        assert!(names.contains(&"operator"), "separators: {names:?}");
        assert!(names.contains(&"string"), "quoted values: {names:?}");
        assert!(names.contains(&"number"), "numeric values: {names:?}");
        assert!(names.contains(&"boolean"), "boolean values: {names:?}");
        assert!(names.contains(&"comment"), "comments: {names:?}");

        let mut config = SyntectHighlighter::new("config").unwrap();
        config.parse_text("server {\n  listen 8080;\n  server_name example.com;\n  # proxy\n  proxy_pass http://backend;\n}\n");
        let names: Vec<&str> = config.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"keyword"), "directives: {names:?}");
        assert!(names.contains(&"number"), "numbers: {names:?}");
        assert!(names.contains(&"constant"), "arguments: {names:?}");
        assert!(names.contains(&"punctuation"), "braces and semicolons: {names:?}");
        assert!(names.contains(&"comment"), "comments: {names:?}");

        let mut properties = SyntectHighlighter::new("properties").unwrap();
        properties.parse_text("! header\napp.name = Sasori\napp.port: 9000\n");
        let names: Vec<&str> = properties.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "properties comments: {names:?}");
        assert!(names.contains(&"property"), "properties keys: {names:?}");
        assert!(names.contains(&"number"), "properties numbers: {names:?}");
    }

    #[test]
    fn dockerfile_makefile_and_ignore_files_highlight_common_tokens() {
        let mut dockerfile = SyntectHighlighter::new("dockerfile").unwrap();
        dockerfile.parse_text("# image\nFROM rust:1.85 AS build\nENV PORT=$PORT\nRUN cargo build --release\n");
        let names: Vec<&str> = dockerfile.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "docker comments: {names:?}");
        assert!(names.contains(&"keyword"), "docker instructions: {names:?}");
        assert!(names.contains(&"escape"), "docker variables: {names:?}");

        let mut makefile = SyntectHighlighter::new("makefile").unwrap();
        makefile.parse_text("# build\nall: app\n\tcargo build\n");
        let names: Vec<&str> = makefile.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "make comments: {names:?}");

        let mut ignore = SyntectHighlighter::new("ignore").unwrap();
        ignore.parse_text("# outputs\ntarget/\n!important.log\n*.tmp\n");
        let names: Vec<&str> = ignore.highlights.iter().map(|(_, name)| *name).collect();
        assert!(names.contains(&"comment"), "ignore comments: {names:?}");
        assert!(names.contains(&"operator"), "negation and globs: {names:?}");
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
