//! Fast zero-dependency single-pass syntax highlighter for common languages and configs.
use crate::ui::{Theme, color};
use rune::Color;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Go,
    C,
    Cpp,
    Zig,
    Java,
    Kotlin,
    Swift,
    CSharp,
    Ruby,
    Php,
    Lua,
    Shell,
    Json,
    Toml,
    Yaml,
    Ini,
    Sql,
    Css,
    Markup,
    Diff,
    Generic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Comment,
    String,
    Number,
    Keyword,
    Type,
    Function,
    Attr,
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

impl Lang {
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match name.as_str() {
            "makefile" | "gnumakefile" | "justfile" | "dockerfile" | ".gitignore"
            | ".gitattributes" | ".editorconfig" | ".env" | ".bashrc" | ".zshrc" | ".profile" => {
                return Some(if name == "dockerfile" || name.starts_with('.') {
                    if name == ".editorconfig" {
                        Self::Ini
                    } else {
                        Self::Shell
                    }
                } else {
                    Self::Shell
                });
            }
            "cargo.lock" => return Some(Self::Toml),
            _ if name.starts_with(".env.") => return Some(Self::Shell),
            _ => {}
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        Self::from_ext(&ext)
    }

    pub fn from_ext(ext: &str) -> Option<Self> {
        Some(match ext {
            "rs" => Self::Rust,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "ts" | "mts" | "cts" | "tsx" => Self::TypeScript,
            "py" | "pyi" | "pyw" => Self::Python,
            "go" => Self::Go,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "inl" => Self::Cpp,
            "zig" => Self::Zig,
            "java" => Self::Java,
            "kt" | "kts" => Self::Kotlin,
            "swift" => Self::Swift,
            "cs" => Self::CSharp,
            "rb" => Self::Ruby,
            "php" => Self::Php,
            "lua" => Self::Lua,
            "sh" | "bash" | "zsh" | "fish" | "mk" => Self::Shell,
            "json" | "jsonc" | "json5" => Self::Json,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "ini" | "cfg" | "conf" | "properties" => Self::Ini,
            "sql" => Self::Sql,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "xml" | "svg" | "vue" | "svelte" | "astro" => Self::Markup,
            "diff" | "patch" => Self::Diff,
            "graphql" | "gql" | "proto" | "nix" | "r" | "ex" | "exs" | "hs" | "dart" | "scala" => {
                Self::Generic
            }
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Zig => "Zig",
            Self::Java => "Java",
            Self::Kotlin => "Kotlin",
            Self::Swift => "Swift",
            Self::CSharp => "C#",
            Self::Ruby => "Ruby",
            Self::Php => "PHP",
            Self::Lua => "Lua",
            Self::Shell => "Shell",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
            Self::Ini => "Config",
            Self::Sql => "SQL",
            Self::Css => "CSS",
            Self::Markup => "Markup",
            Self::Diff => "Diff",
            Self::Generic => "Code",
        }
    }

    pub fn indent(self) -> &'static str {
        match self {
            Self::Go | Self::MakefilePlaceholder => "\t",
            Self::JavaScript
            | Self::TypeScript
            | Self::Json
            | Self::Yaml
            | Self::Css
            | Self::Markup
            | Self::Ruby
            | Self::Lua => "  ",
            _ => "    ",
        }
    }

    const fn has_slash_comments(self) -> bool {
        !matches!(
            self,
            Self::Python
                | Self::Ruby
                | Self::Shell
                | Self::Toml
                | Self::Yaml
                | Self::Ini
                | Self::Sql
                | Self::Diff
                | Self::Markup
                | Self::Lua
        )
    }

    const fn has_hash_comments(self) -> bool {
        matches!(
            self,
            Self::Python
                | Self::Ruby
                | Self::Shell
                | Self::Toml
                | Self::Yaml
                | Self::Ini
                | Self::Php
                | Self::Generic
        )
    }

    const fn has_dash_comments(self) -> bool {
        matches!(self, Self::Sql | Self::Lua | Self::Generic)
    }

    const fn has_backtick_strings(self) -> bool {
        matches!(
            self,
            Self::JavaScript
                | Self::TypeScript
                | Self::Go
                | Self::Sql
                | Self::Shell
                | Self::Generic
        )
    }
}

impl Lang {
    // Kept private so `indent` matches cleanly without unused variants.
    #[allow(non_upper_case_globals)]
    const MakefilePlaceholder: Lang = Lang::Shell;
}

pub fn token_color(kind: TokenKind, t: &Theme) -> Color {
    if t.light {
        match kind {
            TokenKind::Comment => color("#6e7781"),
            TokenKind::String => color("#116329"),
            TokenKind::Number => color("#b45309"),
            TokenKind::Keyword => color("#8250df"),
            TokenKind::Type => color("#0550ae"),
            TokenKind::Function => color("#0969da"),
            TokenKind::Attr => color("#953800"),
            TokenKind::Key => color("#0550ae"),
        }
    } else {
        match kind {
            TokenKind::Comment => color("#6e7387"),
            TokenKind::String => color("#a3be8c"),
            TokenKind::Number => color("#ffab70"),
            TokenKind::Keyword => color("#c792ea"),
            TokenKind::Type => color("#7dcfff"),
            TokenKind::Function => color("#82aaff"),
            TokenKind::Attr => color("#e5c07b"),
            TokenKind::Key => color("#7dcfff"),
        }
    }
}

pub fn highlight(text: &str, lang: Lang) -> Vec<Token> {
    if matches!(lang, Lang::Diff) {
        return highlight_diff(text);
    }
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::with_capacity((len / 12).min(64_000));
    let mut i = 0usize;
    let mut line_start = true;

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            i += 1;
            line_start = true;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }

        // Markup comments & tags.
        if lang == Lang::Markup && b == b'<' {
            if bytes[i..].starts_with(b"<!--") {
                let end = find_sub(&bytes[i + 4..], b"-->").map_or(len, |p| i + 4 + p + 3);
                tokens.push(Token {
                    start: i,
                    end,
                    kind: TokenKind::Comment,
                });
                i = end;
                line_start = false;
                continue;
            }
            let start = i;
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?') {
                i += 1;
            }
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            if i > start + 1 {
                tokens.push(Token {
                    start,
                    end: i,
                    kind: TokenKind::Keyword,
                });
            }
            line_start = false;
            continue;
        }

        // Section headers for TOML / INI.
        if matches!(lang, Lang::Toml | Lang::Ini) && line_start && b == b'[' {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(len, |p| i + p);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Type,
            });
            i = end;
            continue;
        }

        // Comments.
        if lang.has_slash_comments() && b == b'/' && i + 1 < len {
            if bytes[i + 1] == b'/' {
                let end = bytes[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(len, |p| i + p);
                tokens.push(Token {
                    start: i,
                    end,
                    kind: TokenKind::Comment,
                });
                i = end;
                continue;
            }
            if bytes[i + 1] == b'*' {
                let end = find_sub(&bytes[i + 2..], b"*/").map_or(len, |p| i + 2 + p + 2);
                tokens.push(Token {
                    start: i,
                    end,
                    kind: TokenKind::Comment,
                });
                i = end;
                line_start = false;
                continue;
            }
        }
        if lang == Lang::Css && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let end = find_sub(&bytes[i + 2..], b"*/").map_or(len, |p| i + 2 + p + 2);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if lang.has_hash_comments() && b == b'#' {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(len, |p| i + p);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }
        if lang.has_dash_comments() && b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(len, |p| i + p);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Comment,
            });
            i = end;
            continue;
        }

        // Attributes / decorators / preprocessor directives.
        if (lang == Lang::Rust
            && b == b'#'
            && i + 1 < len
            && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
            || (matches!(lang, Lang::C | Lang::Cpp) && line_start && b == b'#')
        {
            let end = if lang == Lang::Rust {
                find_sub(&bytes[i..], b"]").map_or(len, |p| i + p + 1)
            } else {
                bytes[i..]
                    .iter()
                    .position(|&c| c == b'\n')
                    .map_or(len, |p| i + p)
            };
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Attr,
            });
            i = end;
            line_start = false;
            continue;
        }
        if b == b'@'
            && matches!(
                lang,
                Lang::Python
                    | Lang::JavaScript
                    | Lang::TypeScript
                    | Lang::Java
                    | Lang::Kotlin
                    | Lang::Swift
                    | Lang::Css
            )
        {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            if i > start + 1 {
                tokens.push(Token {
                    start,
                    end: i,
                    kind: TokenKind::Attr,
                });
            }
            line_start = false;
            continue;
        }

        // Triple-quoted Python strings.
        if lang == Lang::Python
            && (bytes[i..].starts_with(b"\"\"\"") || bytes[i..].starts_with(b"'''"))
        {
            let delim = &bytes[i..i + 3];
            let start = i;
            i += 3;
            let end = find_sub(&bytes[i..], delim).map_or(len, |p| i + p + 3);
            tokens.push(Token {
                start,
                end,
                kind: TokenKind::String,
            });
            i = end;
            line_start = false;
            continue;
        }

        // Strings.
        if b == b'"' || b == b'\'' || (b == b'`' && lang.has_backtick_strings()) {
            // Skip Rust lifetime tokens like `'a` or `'static`.
            if lang == Lang::Rust
                && b == b'\''
                && i + 1 < len
                && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
                && !(i + 2 < len && bytes[i + 2] == b'\'')
            {
                let start = i;
                i += 1;
                while i < len && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                tokens.push(Token {
                    start,
                    end: i,
                    kind: TokenKind::Attr,
                });
                line_start = false;
                continue;
            }
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                let c = bytes[i];
                if c == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    break;
                }
                if c == b'\n' && quote != b'`' {
                    break;
                }
                i += 1;
            }
            let kind = if matches!(lang, Lang::Json) && next_non_ws(bytes, i) == Some(b':') {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            tokens.push(Token {
                start,
                end: i,
                kind,
            });
            line_start = false;
            continue;
        }

        // Numbers.
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.')) {
                i += 1;
            }
            tokens.push(Token {
                start,
                end: i,
                kind: TokenKind::Number,
            });
            line_start = false;
            continue;
        }

        // Identifiers, keywords, types, functions, config keys.
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len
                && (is_ident_cont(bytes[i])
                    || (matches!(lang, Lang::Css | Lang::Yaml) && bytes[i] == b'-'))
            {
                i += 1;
            }
            let word = &text[start..i];
            let kind = if matches!(lang, Lang::Toml | Lang::Yaml | Lang::Ini)
                && matches!(next_non_ws(bytes, i), Some(b'=' | b':'))
                && !is_bool_or_null(word)
            {
                Some(TokenKind::Key)
            } else if lang == Lang::Css && next_non_ws(bytes, i) == Some(b':') {
                Some(TokenKind::Key)
            } else if lang == Lang::Rust
                && i < len
                && bytes[i] == b'!'
                && !(i + 1 < len && bytes[i + 1] == b'=')
            {
                i += 1;
                Some(TokenKind::Attr)
            } else if is_bool_or_null(word) {
                Some(TokenKind::Number)
            } else if is_keyword(lang, word) {
                Some(TokenKind::Keyword)
            } else if is_type(lang, word)
                || (matches!(
                    lang,
                    Lang::Rust
                        | Lang::Go
                        | Lang::Java
                        | Lang::Kotlin
                        | Lang::Swift
                        | Lang::CSharp
                        | Lang::TypeScript
                        | Lang::Zig
                ) && word.as_bytes()[0].is_ascii_uppercase()
                    && word.bytes().any(|c| c.is_ascii_lowercase()))
            {
                Some(TokenKind::Type)
            } else if next_non_ws(bytes, i) == Some(b'(') {
                Some(TokenKind::Function)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push(Token {
                    start,
                    end: i,
                    kind,
                });
            }
            line_start = false;
            continue;
        }

        i += 1;
        line_start = false;
    }

    tokens
}

fn highlight_diff(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut off = 0usize;
    for line in text.split('\n') {
        let len = line.len();
        let kind =
            if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
                Some(TokenKind::Attr)
            } else if line.starts_with("@@") {
                Some(TokenKind::Type)
            } else if line.starts_with('+') {
                Some(TokenKind::String)
            } else if line.starts_with('-') {
                Some(TokenKind::Number)
            } else {
                None
            };
        if let Some(kind) = kind {
            tokens.push(Token {
                start: off,
                end: off + len,
                kind,
            });
        }
        off += len + 1;
    }
    tokens
}

fn find_sub(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn next_non_ws(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    bytes.get(i).copied()
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_bool_or_null(word: &str) -> bool {
    matches!(
        word,
        "true" | "false" | "True" | "False" | "None" | "null" | "nil" | "undefined" | "NULL"
    )
}

fn is_keyword(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "const"
                | "static"
                | "struct"
                | "enum"
                | "trait"
                | "impl"
                | "type"
                | "where"
                | "pub"
                | "crate"
                | "super"
                | "self"
                | "Self"
                | "mod"
                | "use"
                | "as"
                | "in"
                | "for"
                | "while"
                | "loop"
                | "if"
                | "else"
                | "match"
                | "return"
                | "break"
                | "continue"
                | "async"
                | "await"
                | "move"
                | "ref"
                | "unsafe"
                | "extern"
                | "dyn"
                | "box"
        ),
        Lang::JavaScript | Lang::TypeScript => matches!(
            word,
            "const"
                | "let"
                | "var"
                | "function"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "import"
                | "export"
                | "from"
                | "as"
                | "class"
                | "extends"
                | "implements"
                | "interface"
                | "type"
                | "enum"
                | "new"
                | "this"
                | "super"
                | "async"
                | "await"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "typeof"
                | "instanceof"
                | "in"
                | "of"
                | "void"
                | "delete"
                | "yield"
                | "private"
                | "public"
                | "protected"
                | "readonly"
                | "satisfies"
                | "declare"
        ),
        Lang::Python => matches!(
            word,
            "def"
                | "class"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "while"
                | "break"
                | "continue"
                | "import"
                | "from"
                | "as"
                | "pass"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "yield"
                | "lambda"
                | "and"
                | "or"
                | "not"
                | "in"
                | "is"
                | "async"
                | "await"
                | "global"
                | "nonlocal"
                | "assert"
                | "del"
                | "match"
                | "case"
        ),
        Lang::Go => matches!(
            word,
            "func"
                | "package"
                | "import"
                | "var"
                | "const"
                | "type"
                | "struct"
                | "interface"
                | "map"
                | "chan"
                | "go"
                | "defer"
                | "select"
                | "case"
                | "default"
                | "switch"
                | "if"
                | "else"
                | "for"
                | "range"
                | "return"
                | "break"
                | "continue"
                | "fallthrough"
        ),
        Lang::Sql => {
            let lower = word.to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "select"
                    | "from"
                    | "where"
                    | "join"
                    | "left"
                    | "right"
                    | "inner"
                    | "outer"
                    | "on"
                    | "group"
                    | "by"
                    | "order"
                    | "limit"
                    | "offset"
                    | "insert"
                    | "into"
                    | "values"
                    | "update"
                    | "set"
                    | "delete"
                    | "create"
                    | "table"
                    | "index"
                    | "drop"
                    | "alter"
                    | "and"
                    | "or"
                    | "not"
                    | "as"
                    | "distinct"
                    | "having"
                    | "union"
                    | "with"
                    | "case"
                    | "when"
                    | "then"
                    | "else"
                    | "end"
                    | "is"
            )
        }
        Lang::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "while"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "in"
                | "function"
                | "return"
                | "exit"
                | "export"
                | "local"
                | "set"
                | "source"
                | "readonly"
        ),
        Lang::Css => matches!(word, "important" | "from" | "to" | "and" | "not" | "only"),
        Lang::Json | Lang::Toml | Lang::Yaml | Lang::Ini | Lang::Markup | Lang::Diff => false,
        _ => matches!(
            word,
            "fn" | "fun"
                | "func"
                | "def"
                | "class"
                | "struct"
                | "enum"
                | "interface"
                | "trait"
                | "if"
                | "else"
                | "elif"
                | "for"
                | "while"
                | "loop"
                | "switch"
                | "match"
                | "case"
                | "return"
                | "break"
                | "continue"
                | "const"
                | "let"
                | "var"
                | "pub"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "import"
                | "export"
                | "package"
                | "namespace"
                | "using"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "new"
                | "this"
                | "self"
                | "async"
                | "await"
                | "end"
                | "do"
                | "then"
                | "sizeof"
                | "typedef"
                | "template"
                | "virtual"
                | "override"
                | "final"
                | "void"
                | "include"
                | "module"
                | "local"
        ),
    }
}

fn is_type(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "bool"
                | "char"
                | "str"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "f32"
                | "f64"
                | "String"
                | "Vec"
                | "Option"
                | "Result"
                | "Box"
                | "Arc"
                | "Rc"
                | "Path"
                | "PathBuf"
                | "HashMap"
                | "HashSet"
                | "BTreeMap"
        ),
        Lang::TypeScript | Lang::JavaScript => matches!(
            word,
            "string"
                | "number"
                | "boolean"
                | "symbol"
                | "bigint"
                | "object"
                | "any"
                | "unknown"
                | "never"
                | "Promise"
                | "Array"
                | "Record"
                | "Map"
                | "Set"
        ),
        Lang::Python => matches!(
            word,
            "int"
                | "float"
                | "str"
                | "bool"
                | "bytes"
                | "list"
                | "dict"
                | "set"
                | "tuple"
                | "object"
                | "Any"
                | "Optional"
                | "Union"
                | "Callable"
        ),
        Lang::Go => matches!(
            word,
            "bool"
                | "byte"
                | "rune"
                | "string"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "float32"
                | "float64"
                | "error"
                | "any"
        ),
        Lang::C | Lang::Cpp | Lang::Zig => matches!(
            word,
            "void"
                | "bool"
                | "char"
                | "short"
                | "int"
                | "long"
                | "float"
                | "double"
                | "signed"
                | "unsigned"
                | "size_t"
                | "ssize_t"
                | "int8_t"
                | "int16_t"
                | "int32_t"
                | "int64_t"
                | "uint8_t"
                | "uint16_t"
                | "uint32_t"
                | "uint64_t"
                | "i32"
                | "u32"
                | "usize"
                | "f32"
                | "f64"
                | "std"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_strings_comments_numbers_and_macros() {
        let src =
            "// note\n#[derive(Debug)]\npub fn add(x: i32) -> i32 { println!(\"hi\"); x + 42 }";
        let toks = highlight(src, Lang::Rust);
        let text_of = |t: &Token| &src[t.start..t.end];
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Comment && text_of(t) == "// note")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Attr && text_of(t) == "#[derive(Debug)]")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Keyword && text_of(t) == "pub")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Keyword && text_of(t) == "fn")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Function && text_of(t) == "add")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Type && text_of(t) == "i32")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Attr && text_of(t) == "println!")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::String && text_of(t) == "\"hi\"")
        );
        assert!(
            toks.iter()
                .any(|t| t.kind == TokenKind::Number && text_of(t) == "42")
        );
    }

    #[test]
    fn detects_code_extensions_and_special_filenames() {
        assert_eq!(Lang::from_path(Path::new("main.rs")), Some(Lang::Rust));
        assert_eq!(
            Lang::from_path(Path::new("app.tsx")),
            Some(Lang::TypeScript)
        );
        assert_eq!(Lang::from_path(Path::new("Dockerfile")), Some(Lang::Shell));
        assert_eq!(Lang::from_path(Path::new("Makefile")), Some(Lang::Shell));
        assert_eq!(Lang::from_path(Path::new("notes.txt")), None);
        assert_eq!(Lang::from_path(Path::new("readme.md")), None);
    }
}
