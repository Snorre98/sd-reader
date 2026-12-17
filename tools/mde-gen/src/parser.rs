//! Parser for the Intake concrete syntax (an M1 model language).

/// Parsed M1 model. Missing sections/attributes are kept as `None` or empty
/// vectors so that the metamodel-driven validator can report them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    pub package: Option<String>,
    pub media_kinds: Vec<MediaKindDef>,
    pub metadata: Option<MetadataDef>,
    pub layouts: Vec<LayoutDef>,
    pub defaults: Option<DefaultsDef>,
    pub workflow: Option<WorkflowDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaKindDef {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MetadataDef {
    pub camera_sources: Option<Vec<String>>,
    pub camera_separator: Option<String>,
    pub camera_fallback: Option<String>,
    pub capture_date_sources: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutDef {
    pub name: String,
    pub template: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DefaultsDef {
    pub destination: Option<String>,
    pub layout: Option<String>,
    pub conflict_policy: Option<String>,
    pub delete_mode: Option<String>,
    pub archive_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowDef {
    pub name: String,
    pub initial: Option<String>,
    pub phases: Vec<String>,
    pub transitions: Vec<TransitionDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionDef {
    pub event: String,
    pub from: Vec<String>,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Str(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Eq,
    Colon,
    Pipe,
    Arrow,
    Eof,
}

#[derive(Debug, Clone)]
struct Spanned {
    tok: Tok,
    line: usize,
    col: usize,
}

fn lex(input: &str) -> Result<Vec<Spanned>, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1usize;
    let mut col = 1usize;

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\n' => {
                i += 1;
                line += 1;
                col = 1;
            }
            ' ' | '\t' | '\r' => {
                i += 1;
                col += 1;
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                    col += 1;
                }
            }
            '"' => {
                let start_line = line;
                let start_col = col;
                i += 1;
                col += 1;
                let mut value = String::new();
                let mut closed = false;
                while i < chars.len() {
                    let c = chars[i];
                    if c == '\n' {
                        return Err(format!(
                            "line {start_line}:{start_col}: unterminated string literal"
                        ));
                    }
                    if c == '"' {
                        i += 1;
                        col += 1;
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        i += 1;
                        col += 1;
                        let Some(&escaped) = chars.get(i) else {
                            return Err(format!(
                                "line {start_line}:{start_col}: unterminated escape sequence"
                            ));
                        };
                        match escaped {
                            '"' => value.push('"'),
                            '\\' => value.push('\\'),
                            'n' => value.push('\n'),
                            't' => value.push('\t'),
                            other => {
                                return Err(format!(
                                    "line {line}:{col}: unknown escape sequence '\\{other}'"
                                ));
                            }
                        }
                        i += 1;
                        col += 1;
                    } else {
                        value.push(c);
                        i += 1;
                        col += 1;
                    }
                }
                if !closed {
                    return Err(format!(
                        "line {start_line}:{start_col}: unterminated string literal"
                    ));
                }
                tokens.push(Spanned {
                    tok: Tok::Str(value),
                    line: start_line,
                    col: start_col,
                });
            }
            '-' if i + 1 < chars.len() && chars[i + 1] == '>' => {
                tokens.push(Spanned {
                    tok: Tok::Arrow,
                    line,
                    col,
                });
                i += 2;
                col += 2;
            }
            '{' | '}' | '[' | ']' | ',' | ';' | '=' | ':' | '|' => {
                let tok = match ch {
                    '{' => Tok::LBrace,
                    '}' => Tok::RBrace,
                    '[' => Tok::LBracket,
                    ']' => Tok::RBracket,
                    ',' => Tok::Comma,
                    ';' => Tok::Semi,
                    '=' => Tok::Eq,
                    ':' => Tok::Colon,
                    '|' => Tok::Pipe,
                    _ => unreachable!(),
                };
                tokens.push(Spanned { tok, line, col });
                i += 1;
                col += 1;
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start_col = col;
                let mut ident = String::new();
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    ident.push(chars[i]);
                    i += 1;
                    col += 1;
                }
                tokens.push(Spanned {
                    tok: Tok::Ident(ident),
                    line,
                    col: start_col,
                });
            }
            other => {
                return Err(format!(
                    "line {line}:{col}: unexpected character '{other}'"
                ));
            }
        }
    }

    tokens.push(Spanned {
        tok: Tok::Eof,
        line,
        col,
    });
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Spanned>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Spanned>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].tok
    }

    fn here(&self) -> (usize, usize) {
        let t = &self.tokens[self.pos];
        (t.line, t.col)
    }

    fn error(&self, message: impl AsRef<str>) -> String {
        let (line, col) = self.here();
        format!("line {line}:{col}: {}", message.as_ref())
    }

    fn bump(&mut self) -> Tok {
        let tok = self.tokens[self.pos].tok.clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn is_ident(&self, word: &str) -> bool {
        matches!(self.peek(), Tok::Ident(found) if found == word)
    }

    fn expect_ident_word(&mut self, word: &str) -> Result<(), String> {
        if self.is_ident(word) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(format!("expected '{word}'")))
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        match self.bump() {
            Tok::Ident(value) => Ok(value),
            other => Err(self.error(format!("expected identifier, found {other:?}"))),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        match self.bump() {
            Tok::Str(value) => Ok(value),
            other => Err(self.error(format!("expected string literal, found {other:?}"))),
        }
    }

    fn expect_simple(&mut self, expected: Tok, description: &str) -> Result<(), String> {
        if *self.peek() == expected {
            self.bump();
            Ok(())
        } else {
            Err(self.error(format!("expected {description}")))
        }
    }

    fn ident_list(&mut self) -> Result<Vec<String>, String> {
        self.expect_simple(Tok::LBracket, "'['")?;
        let mut values = Vec::new();
        while *self.peek() != Tok::RBracket {
            values.push(self.ident()?);
            if *self.peek() == Tok::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect_simple(Tok::RBracket, "']'")?;
        Ok(values)
    }

    fn bare_ident_list(&mut self) -> Result<Vec<String>, String> {
        let mut values = vec![self.ident()?];
        while *self.peek() == Tok::Comma {
            self.bump();
            values.push(self.ident()?);
        }
        Ok(values)
    }

    fn string_list(&mut self) -> Result<Vec<String>, String> {
        self.expect_simple(Tok::LBracket, "'['")?;
        let mut values = Vec::new();
        while *self.peek() != Tok::RBracket {
            values.push(self.string()?);
            if *self.peek() == Tok::Comma {
                self.bump();
            } else {
                break;
            }
        }
        self.expect_simple(Tok::RBracket, "']'")?;
        Ok(values)
    }

    fn parse_media(&mut self) -> Result<MediaKindDef, String> {
        let name = self.ident()?;
        self.expect_simple(Tok::LBrace, "'{'")?;
        self.expect_ident_word("extensions")?;
        let extensions = self.string_list()?;
        self.expect_simple(Tok::RBrace, "'}'")?;
        Ok(MediaKindDef { name, extensions })
    }

    fn parse_metadata(&mut self) -> Result<MetadataDef, String> {
        self.expect_simple(Tok::LBrace, "'{'")?;
        let mut meta = MetadataDef::default();

        while *self.peek() != Tok::RBrace {
            if *self.peek() == Tok::Eof {
                return Err(self.error("unterminated metadata block"));
            }
            let keyword = self.ident()?;
            match keyword.as_str() {
                "camera" => {
                    if meta.camera_sources.is_some() {
                        return Err(self.error("duplicate 'camera' metadata rule"));
                    }
                    self.expect_ident_word("combine")?;
                    let sources = self.ident_list()?;
                    self.expect_ident_word("separator")?;
                    let separator = self.string()?;
                    self.expect_ident_word("fallback")?;
                    let fallback = self.string()?;
                    self.expect_simple(Tok::Semi, "';'")?;
                    meta.camera_sources = Some(sources);
                    meta.camera_separator = Some(separator);
                    meta.camera_fallback = Some(fallback);
                }
                "capture_date" => {
                    if meta.capture_date_sources.is_some() {
                        return Err(self.error("duplicate 'capture_date' metadata rule"));
                    }
                    self.expect_ident_word("priority")?;
                    let sources = self.ident_list()?;
                    self.expect_simple(Tok::Semi, "';'")?;
                    meta.capture_date_sources = Some(sources);
                }
                other => {
                    return Err(self.error(format!("unknown metadata rule '{other}'")));
                }
            }
        }
        self.bump();
        Ok(meta)
    }

    fn parse_defaults(&mut self) -> Result<DefaultsDef, String> {
        self.expect_simple(Tok::LBrace, "'{'")?;
        let mut defaults = DefaultsDef::default();

        while *self.peek() != Tok::RBrace {
            if *self.peek() == Tok::Eof {
                return Err(self.error("unterminated defaults block"));
            }
            let keyword = self.ident()?;
            match keyword.as_str() {
                "destination" => {
                    if defaults.destination.is_some() {
                        return Err(self.error("duplicate 'destination' default"));
                    }
                    defaults.destination = Some(self.ident()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "layout" => {
                    if defaults.layout.is_some() {
                        return Err(self.error("duplicate 'layout' default"));
                    }
                    defaults.layout = Some(self.ident()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "conflict_policy" => {
                    if defaults.conflict_policy.is_some() {
                        return Err(self.error("duplicate 'conflict_policy' default"));
                    }
                    defaults.conflict_policy = Some(self.ident()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "delete_mode" => {
                    if defaults.delete_mode.is_some() {
                        return Err(self.error("duplicate 'delete_mode' default"));
                    }
                    defaults.delete_mode = Some(self.ident()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "archive_dir" => {
                    if defaults.archive_dir.is_some() {
                        return Err(self.error("duplicate 'archive_dir' default"));
                    }
                    defaults.archive_dir = Some(self.string()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                other => {
                    return Err(self.error(format!("unknown default '{other}'")));
                }
            }
        }
        self.bump();
        Ok(defaults)
    }

    fn parse_workflow(&mut self) -> Result<WorkflowDef, String> {
        let name = self.ident()?;
        self.expect_simple(Tok::LBrace, "'{'")?;
        let mut initial = None;
        let mut phases = Vec::new();
        let mut transitions = Vec::new();

        while *self.peek() != Tok::RBrace {
            if *self.peek() == Tok::Eof {
                return Err(self.error("unterminated workflow block"));
            }
            let keyword = self.ident()?;
            match keyword.as_str() {
                "initial" => {
                    if initial.is_some() {
                        return Err(self.error("duplicate 'initial' phase declaration"));
                    }
                    initial = Some(self.ident()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "phase" => {
                    phases.extend(self.bare_ident_list()?);
                    self.expect_simple(Tok::Semi, "';'")?;
                }
                "transition" => {
                    let event = self.ident()?;
                    self.expect_simple(Tok::Colon, "':'")?;
                    let mut from = vec![self.ident()?];
                    while *self.peek() == Tok::Pipe {
                        self.bump();
                        from.push(self.ident()?);
                    }
                    self.expect_simple(Tok::Arrow, "'->'")?;
                    let to = self.ident()?;
                    self.expect_simple(Tok::Semi, "';'")?;
                    transitions.push(TransitionDef { event, from, to });
                }
                other => {
                    return Err(self.error(format!("unknown workflow item '{other}'")));
                }
            }
        }
        self.bump();
        Ok(WorkflowDef {
            name,
            initial,
            phases,
            transitions,
        })
    }
}

/// Parses an Intake M1 model from source text.
pub fn parse_model(source: &str) -> Result<Model, String> {
    let tokens = lex(source)?;
    let mut parser = Parser::new(tokens);
    let mut model = Model::default();

    while *parser.peek() != Tok::Eof {
        let keyword = parser.ident()?;
        match keyword.as_str() {
            "package" => {
                if model.package.is_some() {
                    return Err(parser.error("duplicate 'package' declaration"));
                }
                model.package = Some(parser.ident()?);
                parser.expect_simple(Tok::Semi, "';'")?;
            }
            "media" => {
                model.media_kinds.push(parser.parse_media()?);
            }
            "metadata" => {
                if model.metadata.is_some() {
                    return Err(parser.error("duplicate 'metadata' block"));
                }
                model.metadata = Some(parser.parse_metadata()?);
            }
            "layout" => {
                let name = parser.ident()?;
                parser.expect_simple(Tok::Eq, "'='")?;
                let template = parser.string()?;
                parser.expect_simple(Tok::Semi, "';'")?;
                model.layouts.push(LayoutDef { name, template });
            }
            "defaults" => {
                if model.defaults.is_some() {
                    return Err(parser.error("duplicate 'defaults' block"));
                }
                model.defaults = Some(parser.parse_defaults()?);
            }
            "workflow" => {
                if model.workflow.is_some() {
                    return Err(parser.error("duplicate 'workflow' block"));
                }
                model.workflow = Some(parser.parse_workflow()?);
            }
            other => {
                return Err(parser.error(format!("unknown top-level declaration '{other}'")));
            }
        }
    }

    Ok(model)
}
