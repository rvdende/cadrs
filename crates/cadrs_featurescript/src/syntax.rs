//! FeatureScript's grammar: tokens, the tree, and the parser.

use std::rc::Rc;

/// Where a parse or a run failed, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    /// Punctuation and operators, longest first.
    Op(&'static str),
    Eof,
}

const OPS: &[&str] = &[
    "||=", "&&=", "::", "->", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "^=",
    "%=", "~=", "(", ")", "[", "]", "{", "}", ",", ";", ":", ".", "?", "+", "-", "*", "/", "%",
    "^", "~", "<", ">", "=", "!", "#", "@",
];

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, SyntaxError> {
    let b = src.as_bytes();
    let (mut i, mut line) = (0, 1);
    let mut out = Vec::new();
    'outer: while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            while i < b.len() && !b[i..].starts_with(b"*/") {
                line += (b[i] == b'\n') as usize;
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let text = &src[start..i];
            let n = text.parse().map_err(|_| SyntaxError {
                line,
                message: format!("not a number: {text}"),
            })?;
            out.push((Tok::Num(n), line));
        } else if c == b'"' || c == b'\'' {
            let mut s = String::new();
            i += 1;
            loop {
                let Some(&d) = b.get(i) else {
                    return Err(SyntaxError {
                        line,
                        message: "a string without its end".into(),
                    });
                };
                if d == c {
                    i += 1;
                    break;
                }
                if d == b'\\' {
                    i += 1;
                    match b.get(i) {
                        Some(b'n') => s.push('\n'),
                        Some(b't') => s.push('\t'),
                        Some(&e) => s.push(e as char),
                        None => {}
                    }
                    i += 1;
                    continue;
                }
                let ch = src[i..].chars().next().unwrap();
                line += (ch == '\n') as usize;
                s.push(ch);
                i += ch.len_utf8();
            }
            out.push((Tok::Str(s), line));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((Tok::Ident(src[start..i].to_string()), line));
        } else {
            for op in OPS {
                if b[i..].starts_with(op.as_bytes()) {
                    out.push((Tok::Op(op), line));
                    i += op.len();
                    continue 'outer;
                }
            }
            return Err(SyntaxError {
                line,
                message: format!(
                    "unexpected character {:?}",
                    src[i..].chars().next().unwrap()
                ),
            });
        }
    }
    out.push((Tok::Eof, line));
    Ok(out)
}

/// An expression, with the line it starts on.
#[derive(Debug)]
pub struct Expr {
    pub line: usize,
    pub kind: ExprKind,
}

#[derive(Debug)]
pub enum ExprKind {
    Num(f64),
    Str(Rc<str>),
    Bool(bool),
    Undefined,
    Name(Rc<str>),
    Array(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    /// `new box(e)`
    NewBox(Box<Expr>),
    Lambda(Rc<Function>),
    Unary(&'static str, Box<Expr>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Member(Box<Expr>, Rc<str>),
    /// `b[]`
    Deref(Box<Expr>),
    /// `e is T`
    Is(Box<Expr>, Rc<str>),
    /// `e as T`
    As(Box<Expr>, Rc<str>),
    /// `try(e)`: undefined where `e` throws.
    Try(Box<Expr>),
}

#[derive(Debug)]
pub struct Param {
    pub name: Rc<str>,
    /// The type after `is`, checked at the call.
    pub ty: Option<Rc<str>>,
}

#[derive(Debug)]
pub struct Function {
    pub name: Option<Rc<str>>,
    pub params: Vec<Param>,
    pub precondition: Option<Vec<Stmt>>,
    pub body: Vec<Stmt>,
    pub line: usize,
}

#[derive(Debug)]
pub struct Stmt {
    pub line: usize,
    pub kind: StmtKind,
}

#[derive(Debug)]
pub enum StmtKind {
    /// `var x = e;` or `const x = e;`
    Let(Rc<str>, Option<Expr>, bool),
    Assign(Expr, &'static str, Expr),
    Expr(Expr),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    For(
        Option<Box<Stmt>>,
        Option<Expr>,
        Option<Box<Stmt>>,
        Box<Stmt>,
    ),
    /// `for (var a in e)`, or with a second name `for (var k, v in map)`.
    ForIn(Rc<str>, Option<Rc<str>>, Expr, Box<Stmt>),
    Return(Option<Expr>),
    Break,
    Continue,
    Throw(Expr),
    /// `try { } catch (e) { }`; `try silent { }` has no handler.
    Try(Vec<Stmt>, Option<(Option<Rc<str>>, Vec<Stmt>)>),
    Block(Vec<Stmt>),
}

/// What a module declares at its top level.
#[derive(Debug)]
pub enum Item {
    Function(Rc<Function>),
    /// A predicate is a function of asserts: true where they all hold.
    Predicate(Rc<Function>),
    Const(Rc<str>, Expr),
    Enum(Rc<str>, Vec<Rc<str>>),
    /// `type T typecheck canBeT;`
    Type(Rc<str>, Rc<str>),
    /// `import(path : "...", version : "...");`
    Import(String),
}

/// A file: a Feature Studio's module, or the one function Onshape's `evalFeatureScript` takes.
#[derive(Debug)]
pub enum Source {
    Module(Vec<Item>),
    Lambda(Rc<Function>),
}

pub fn parse(src: &str) -> Result<Source, SyntaxError> {
    let mut p = Parser {
        toks: lex(src)?,
        at: 0,
    };
    if p.is_ident("function") && p.peek_at(1) == &Tok::Op("(") {
        let Expr {
            kind: ExprKind::Lambda(f),
            ..
        } = p.primary()?
        else {
            unreachable!()
        };
        p.eat_op(";");
        p.expect_eof()?;
        return Ok(Source::Lambda(f));
    }
    let mut items = Vec::new();
    while p.peek() != &Tok::Eof {
        if let Some(i) = p.item()? {
            items.push(i);
        }
    }
    Ok(Source::Module(items))
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    at: usize,
}

type R<T> = Result<T, SyntaxError>;

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.at].0
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.at + n).min(self.toks.len() - 1)].0
    }

    fn line(&self) -> usize {
        self.toks[self.at].1
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.at].0.clone();
        if self.at + 1 < self.toks.len() {
            self.at += 1;
        }
        t
    }

    fn err<T>(&self, message: impl Into<String>) -> R<T> {
        Err(SyntaxError {
            line: self.line(),
            message: message.into(),
        })
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    fn is_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Tok::Ident(i) if i == name)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        let hit = self.is_op(op);
        if hit {
            self.next();
        }
        hit
    }

    fn eat_ident(&mut self, name: &str) -> bool {
        let hit = self.is_ident(name);
        if hit {
            self.next();
        }
        hit
    }

    fn expect_op(&mut self, op: &str) -> R<()> {
        if self.eat_op(op) {
            Ok(())
        } else {
            self.err(format!("expected `{op}`, found {}", self.show()))
        }
    }

    fn expect_eof(&self) -> R<()> {
        if self.peek() == &Tok::Eof {
            Ok(())
        } else {
            self.err(format!("unexpected {}", self.show()))
        }
    }

    fn show(&self) -> String {
        match self.peek() {
            Tok::Num(n) => n.to_string(),
            Tok::Str(s) => format!("{s:?}"),
            Tok::Ident(i) => format!("`{i}`"),
            Tok::Op(o) => format!("`{o}`"),
            Tok::Eof => "the end of the file".into(),
        }
    }

    fn ident(&mut self) -> R<Rc<str>> {
        match self.next() {
            Tok::Ident(i) => Ok(i.into()),
            _ => {
                self.at -= 1;
                self.err(format!("expected a name, found {}", self.show()))
            }
        }
    }

    /// A type's name, with the module it comes from left off (`geometry::Plane`).
    fn type_name(&mut self) -> R<Rc<str>> {
        let mut name = self.ident()?;
        while self.eat_op("::") {
            name = self.ident()?;
        }
        Ok(name)
    }

    fn item(&mut self) -> R<Option<Item>> {
        if self.eat_op(";") {
            return Ok(None);
        }
        // `FeatureScript 2625;`
        if self.is_ident("FeatureScript") && matches!(self.peek_at(1), Tok::Num(_)) {
            self.next();
            self.next();
            self.expect_op(";")?;
            return Ok(None);
        }
        if self.eat_ident("annotation") {
            self.map_literal()?;
            return Ok(None);
        }
        self.eat_ident("export");
        if self.eat_ident("import") {
            self.expect_op("(")?;
            let mut path = String::new();
            while !self.is_op(")") {
                let key = self.ident()?;
                self.expect_op(":")?;
                let Tok::Str(v) = self.next() else {
                    return self.err("expected a string");
                };
                if &*key == "path" {
                    path = v;
                }
                self.eat_op(",");
            }
            self.expect_op(")")?;
            self.expect_op(";")?;
            return Ok(Some(Item::Import(path)));
        }
        if self.eat_ident("const") {
            let name = self.ident()?;
            if self.eat_ident("is") {
                self.type_name()?;
            }
            self.expect_op("=")?;
            let e = self.expr()?;
            self.expect_op(";")?;
            return Ok(Some(Item::Const(name, e)));
        }
        if self.eat_ident("enum") {
            let name = self.ident()?;
            self.expect_op("{")?;
            let mut values = Vec::new();
            while !self.eat_op("}") {
                if self.eat_ident("annotation") {
                    self.map_literal()?;
                }
                values.push(self.ident()?);
                self.eat_op(",");
            }
            return Ok(Some(Item::Enum(name, values)));
        }
        if self.eat_ident("type") {
            let name = self.ident()?;
            let mut check: Rc<str> = "".into();
            if self.eat_ident("typecheck") {
                check = self.ident()?;
            }
            self.expect_op(";")?;
            return Ok(Some(Item::Type(name, check)));
        }
        let predicate = self.is_ident("predicate");
        if predicate || self.is_ident("function") || self.is_ident("operator") {
            let line = self.line();
            let operator = self.is_ident("operator");
            self.next();
            let name: Rc<str> = if operator {
                match self.next() {
                    Tok::Op(o) => format!("operator{o}").into(),
                    _ => return self.err("expected an operator"),
                }
            } else {
                self.ident()?
            };
            let f = self.function_rest(Some(name), line, predicate)?;
            return Ok(Some(if predicate {
                Item::Predicate(f)
            } else {
                Item::Function(f)
            }));
        }
        self.err(format!("unexpected {} at the top of a module", self.show()))
    }

    /// The parameters, `returns`, `precondition` and body after `function` (and its name).
    fn function_rest(
        &mut self,
        name: Option<Rc<str>>,
        line: usize,
        predicate: bool,
    ) -> R<Rc<Function>> {
        self.expect_op("(")?;
        let mut params = Vec::new();
        while !self.eat_op(")") {
            let name = self.ident()?;
            let ty = if self.eat_ident("is") {
                Some(self.type_name()?)
            } else {
                None
            };
            params.push(Param { name, ty });
            if !self.is_op(")") {
                self.expect_op(",")?;
            }
        }
        if self.eat_ident("returns") {
            self.type_name()?;
        }
        let precondition = if !predicate && self.eat_ident("precondition") {
            Some(self.block()?)
        } else {
            None
        };
        let body = self.block()?;
        Ok(Rc::new(Function {
            name,
            params,
            precondition,
            body,
            line,
        }))
    }

    fn block(&mut self) -> R<Vec<Stmt>> {
        self.expect_op("{")?;
        let mut out = Vec::new();
        while !self.eat_op("}") {
            if self.peek() == &Tok::Eof {
                return self.err("a block without its `}`");
            }
            out.push(self.stmt()?);
        }
        Ok(out)
    }

    fn stmt(&mut self) -> R<Stmt> {
        let line = self.line();
        let kind = self.stmt_kind()?;
        Ok(Stmt { line, kind })
    }

    fn stmt_kind(&mut self) -> R<StmtKind> {
        if self.is_op("{") {
            return Ok(StmtKind::Block(self.block()?));
        }
        if self.eat_op(";") {
            return Ok(StmtKind::Block(vec![]));
        }
        if self.eat_ident("annotation") {
            self.map_literal()?;
            return self.stmt_kind();
        }
        if self.is_ident("var") || self.is_ident("const") {
            let s = self.let_stmt()?;
            self.expect_op(";")?;
            return Ok(s);
        }
        if self.eat_ident("if") {
            self.expect_op("(")?;
            let c = self.expr()?;
            self.expect_op(")")?;
            let then = Box::new(self.stmt()?);
            let other = if self.eat_ident("else") {
                Some(Box::new(self.stmt()?))
            } else {
                None
            };
            return Ok(StmtKind::If(c, then, other));
        }
        if self.eat_ident("while") {
            self.expect_op("(")?;
            let c = self.expr()?;
            self.expect_op(")")?;
            return Ok(StmtKind::While(c, Box::new(self.stmt()?)));
        }
        if self.eat_ident("for") {
            self.expect_op("(")?;
            // `for (var a in e)` and `for (var k, v in e)`
            if self.is_ident("var")
                && (matches!(self.peek_at(2), Tok::Ident(i) if i == "in")
                    || self.peek_at(2) == &Tok::Op(","))
            {
                self.next();
                let a = self.ident()?;
                let b = if self.eat_op(",") {
                    Some(self.ident()?)
                } else {
                    None
                };
                if !self.eat_ident("in") {
                    return self.err("expected `in`");
                }
                let e = self.expr()?;
                self.expect_op(")")?;
                return Ok(StmtKind::ForIn(a, b, e, Box::new(self.stmt()?)));
            }
            let init = if self.is_op(";") {
                None
            } else {
                Some(Box::new(self.simple_stmt()?))
            };
            self.expect_op(";")?;
            let cond = if self.is_op(";") {
                None
            } else {
                Some(self.expr()?)
            };
            self.expect_op(";")?;
            let step = if self.is_op(")") {
                None
            } else {
                Some(Box::new(self.simple_stmt()?))
            };
            self.expect_op(")")?;
            return Ok(StmtKind::For(init, cond, step, Box::new(self.stmt()?)));
        }
        if self.eat_ident("return") {
            let e = if self.is_op(";") {
                None
            } else {
                Some(self.expr()?)
            };
            self.expect_op(";")?;
            return Ok(StmtKind::Return(e));
        }
        if self.eat_ident("break") {
            self.expect_op(";")?;
            return Ok(StmtKind::Break);
        }
        if self.eat_ident("continue") {
            self.expect_op(";")?;
            return Ok(StmtKind::Continue);
        }
        if self.eat_ident("throw") {
            let e = self.expr()?;
            self.expect_op(";")?;
            return Ok(StmtKind::Throw(e));
        }
        if self.is_ident("try") && self.peek_at(1) != &Tok::Op("(") {
            self.next();
            let silent = self.eat_ident("silent");
            let body = self.block()?;
            let handler = if self.eat_ident("catch") {
                let name = if self.eat_op("(") {
                    let n = self.ident()?;
                    self.expect_op(")")?;
                    Some(n)
                } else {
                    None
                };
                Some((name, self.block()?))
            } else if silent {
                Some((None, vec![]))
            } else {
                None
            };
            return Ok(StmtKind::Try(body, handler));
        }
        let s = self.simple_stmt()?;
        self.expect_op(";")?;
        Ok(s.kind)
    }

    fn let_stmt(&mut self) -> R<StmtKind> {
        let constant = self.is_ident("const");
        self.next();
        let name = self.ident()?;
        if self.eat_ident("is") {
            self.type_name()?;
        }
        let init = if self.eat_op("=") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(StmtKind::Let(name, init, constant))
    }

    /// A declaration, an assignment or an expression, without its `;` (a `for`'s parts).
    fn simple_stmt(&mut self) -> R<Stmt> {
        let line = self.line();
        if self.is_ident("var") || self.is_ident("const") {
            let kind = self.let_stmt()?;
            return Ok(Stmt { line, kind });
        }
        let e = self.expr()?;
        for op in ["=", "+=", "-=", "*=", "/=", "^=", "%=", "~=", "||=", "&&="] {
            if self.eat_op(op) {
                let v = self.expr()?;
                return Ok(Stmt {
                    line,
                    kind: StmtKind::Assign(e, op, v),
                });
            }
        }
        Ok(Stmt {
            line,
            kind: StmtKind::Expr(e),
        })
    }

    pub fn expr(&mut self) -> R<Expr> {
        let c = self.binary(0)?;
        if self.eat_op("?") {
            let a = self.expr()?;
            self.expect_op(":")?;
            let b = self.expr()?;
            return Ok(Expr {
                line: c.line,
                kind: ExprKind::Ternary(Box::new(c), Box::new(a), Box::new(b)),
            });
        }
        Ok(c)
    }

    /// Binary operators from the loosest (`level` 0) to the tightest.
    fn binary(&mut self, level: usize) -> R<Expr> {
        const LEVELS: &[&[&str]] = &[
            &["||"],
            &["&&"],
            &["==", "!="],
            &["<", ">", "<=", ">="],
            &["~"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut left = self.binary(level + 1)?;
        loop {
            // `is` and `as` bind as the comparisons do.
            if level == 3 && (self.is_ident("is") || self.is_ident("as")) {
                let is = self.is_ident("is");
                self.next();
                let ty = self.type_name()?;
                let line = left.line;
                let kind = if is {
                    ExprKind::Is(Box::new(left), ty)
                } else {
                    ExprKind::As(Box::new(left), ty)
                };
                left = Expr { line, kind };
                continue;
            }
            let Some(op) = LEVELS[level].iter().find(|o| self.is_op(o)) else {
                return Ok(left);
            };
            self.next();
            let right = self.binary(level + 1)?;
            left = Expr {
                line: left.line,
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
        }
    }

    fn unary(&mut self) -> R<Expr> {
        let line = self.line();
        for op in ["-", "!", "+"] {
            if self.eat_op(op) {
                let e = self.unary()?;
                return Ok(Expr {
                    line,
                    kind: ExprKind::Unary(op, Box::new(e)),
                });
            }
        }
        self.power()
    }

    /// `a ^ b`, tighter than a sign before it and taking one after it: `-2 ^ -2` is −(2⁻²).
    fn power(&mut self) -> R<Expr> {
        let base = self.postfix()?;
        if self.eat_op("^") {
            let exp = self.unary()?;
            return Ok(Expr {
                line: base.line,
                kind: ExprKind::Binary("^", Box::new(base), Box::new(exp)),
            });
        }
        Ok(base)
    }

    fn args(&mut self) -> R<Vec<Expr>> {
        let mut out = Vec::new();
        while !self.eat_op(")") {
            out.push(self.expr()?);
            if !self.is_op(")") {
                self.expect_op(",")?;
            }
        }
        Ok(out)
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = e.line;
            let kind = if self.eat_op("(") {
                ExprKind::Call(Box::new(e), self.args()?)
            } else if self.eat_op("[") {
                if self.eat_op("]") {
                    ExprKind::Deref(Box::new(e))
                } else {
                    let i = self.expr()?;
                    self.expect_op("]")?;
                    ExprKind::Index(Box::new(e), Box::new(i))
                }
            } else if self.eat_op(".") {
                ExprKind::Member(Box::new(e), self.ident()?)
            } else if self.eat_op("->") {
                // `a->f(b)` is `f(a, b)`.
                let f = self.type_name()?;
                self.expect_op("(")?;
                let mut args = vec![e];
                args.extend(self.args()?);
                let callee = Expr {
                    line,
                    kind: ExprKind::Name(f),
                };
                ExprKind::Call(Box::new(callee), args)
            } else {
                return Ok(e);
            };
            e = Expr { line, kind };
        }
    }

    fn map_literal(&mut self) -> R<Vec<(Expr, Expr)>> {
        self.expect_op("{")?;
        let mut out = Vec::new();
        while !self.eat_op("}") {
            let k = self.expr()?;
            self.expect_op(":")?;
            let v = self.expr()?;
            out.push((k, v));
            if !self.is_op("}") {
                self.expect_op(",")?;
            }
        }
        Ok(out)
    }

    fn primary(&mut self) -> R<Expr> {
        let line = self.line();
        let kind = match self.next() {
            Tok::Num(n) => ExprKind::Num(n),
            Tok::Str(s) => ExprKind::Str(s.into()),
            Tok::Op("(") => {
                let e = self.expr()?;
                self.expect_op(")")?;
                return Ok(e);
            }
            Tok::Op("[") => {
                let mut items = Vec::new();
                while !self.eat_op("]") {
                    items.push(self.expr()?);
                    if !self.is_op("]") {
                        self.expect_op(",")?;
                    }
                }
                ExprKind::Array(items)
            }
            Tok::Op("{") => {
                self.at -= 1;
                ExprKind::Map(self.map_literal()?)
            }
            Tok::Ident(i) => match i.as_str() {
                "true" => ExprKind::Bool(true),
                "false" => ExprKind::Bool(false),
                "undefined" => ExprKind::Undefined,
                "inf" => ExprKind::Num(f64::INFINITY),
                "function" => ExprKind::Lambda(self.function_rest(None, line, false)?),
                "new" => {
                    if !self.eat_ident("box") {
                        return self.err("expected `box` after `new`");
                    }
                    self.expect_op("(")?;
                    let e = self.expr()?;
                    self.expect_op(")")?;
                    ExprKind::NewBox(Box::new(e))
                }
                "try" if self.is_op("(") => {
                    self.next();
                    self.eat_ident("silent");
                    let e = self.expr()?;
                    self.expect_op(")")?;
                    ExprKind::Try(Box::new(e))
                }
                _ => {
                    let mut name: Rc<str> = i.into();
                    while self.eat_op("::") {
                        name = self.ident()?;
                    }
                    ExprKind::Name(name)
                }
            },
            _ => {
                self.at -= 1;
                return self.err(format!("unexpected {}", self.show()));
            }
        };
        Ok(Expr { line, kind })
    }
}
