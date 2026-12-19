//! Mods written in Lua: a folder with `main.lua`, run by the Lua runtime plugin (`lua/` in
//! this repository; Thunderstore package [`RUNTIME`]). What script mods have in common
//! (packing, testing, the game's classes) is in scripts.rs; this is Lua's own: starting a
//! mod, checking scripts, rewriting Lua 5.4 for the runtime's Lua 5.2, and suggestions.

use std::{
    fs,
    path::{Path, PathBuf},
};

use full_moon::{
    ast::{
        BinOp, Call, Expression, FunctionArgs, FunctionCall, Index, LocalAssignment, Prefix,
        Suffix, UnOp, Var,
        punctuated::{Pair, Punctuated},
        span::ContainedSpan,
    },
    tokenizer::{Symbol, Token, TokenReference, TokenType},
    visitors::VisitorMut,
};

use crate::scripts::{
    self, ApiFunction, Suggestion, Symbols, SyntaxError, classes, field, first_string, hookable,
    members, open_call, split_at,
};

/// The runtime on Thunderstore, which Lua mods list as a dependency.
pub const RUNTIME: &str = "Totoriel-LuaRuntime";
pub const RUNTIME_VERSION: &str = "1.0.0";
const RUNTIME_DLL: &[u8] = include_bytes!("../resources/lua/TotosModLoader.Lua.dll");
const MOONSHARP_DLL: &[u8] = include_bytes!("../resources/lua/MoonSharp.Interpreter.dll");
/// The icon new Lua mods start with (the publish checks ask for a real one).
pub const PLACEHOLDER_ICON: &[u8] = include_bytes!("../resources/lua/mod-icon.png");

/// The file the runtime runs first.
pub const ENTRY: &str = "main.lua";

// --- New projects ---

/// Writes a new Lua project into `dir` (which must not exist yet).
pub fn create(dir: &Path, name: &str, author: &str, description: &str) -> Result<(), String> {
    let description = scripts::description_or_default(name, description);
    let readme = format!("# {}\n\n{description}\n", name.replace('_', " "));
    let toml = scripts::manifest_toml(
        name,
        author,
        &description,
        "Lua",
        (RUNTIME, RUNTIME_VERSION),
    );
    scripts::write_new(
        dir,
        &[
            (ENTRY, starter(name).as_bytes()),
            ("README.md", readme.as_bytes()),
            ("thunderstore/thunderstore.toml", toml.as_bytes()),
            ("thunderstore/icon.png", PLACEHOLDER_ICON),
            (".gitignore", b"thunderstore/dist/\n"),
        ],
    )
}

fn starter(name: &str) -> String {
    let title = name.replace('_', " ");
    format!(
        r#"-- {title}: a Hollow Knight: Silksong mod, in Lua.
--
-- The game runs this file when it starts. While the game runs
-- (▶ Test in game), each change you save starts the mod again.
-- log() writes to the Game log below. Start typing for suggestions;
-- everything mods can do is in the Lua runtime's guide:
-- https://github.com/totoriel/TotosModLoader/blob/main/lua/README.md

log("{title} is running!")

-- Each time a scene (a room, a menu) finishes loading.
on_scene(function(name)
    log("Now in " .. name)
end)

-- Press F5 in the game.
on_key("F5", function()
    log("F5 pressed!")
end)
"#
    )
}

// --- Checking scripts ---

/// The syntax errors in a Lua script (up to Lua 5.4: see [`to_runtime`]).
pub fn check(code: &str) -> Vec<SyntaxError> {
    match full_moon::parse(code) {
        Ok(_) => Vec::new(),
        Err(errors) => syntax_errors(&errors),
    }
}

fn syntax_errors(errors: &[full_moon::Error]) -> Vec<SyntaxError> {
    errors
        .iter()
        .map(|e| {
            let (start, _) = e.range();
            SyntaxError {
                line: u32::try_from(start.line()).unwrap_or(1).max(1),
                col: u32::try_from(start.character()).unwrap_or(1).max(1),
                message: tidy(&e.error_message()),
            }
        })
        .collect()
}

// --- Lua 5.3 and 5.4, for the runtime's Lua 5.2 ---

/// A script as the runtime (MoonSharp, Lua 5.2) can run it: `a // b` becomes
/// `math.floor((a) / (b))`, the bitwise operators (`& | ~ << >>`) become `bit32` calls,
/// and `<const>`/`<close>` go. Every line stays where it was, so the game's error
/// messages point at the right line of the original.
pub fn to_runtime(code: &str) -> Result<String, Vec<SyntaxError>> {
    let ast = full_moon::parse(code).map_err(|errors| syntax_errors(&errors))?;
    Ok(Lua52.visit_ast(ast).to_string())
}

struct Lua52;

impl VisitorMut for Lua52 {
    fn visit_expression_end(&mut self, node: Expression) -> Expression {
        match node {
            Expression::BinaryOperator { lhs, binop, rhs } => {
                let function = match &binop {
                    BinOp::DoubleSlash(_) => "floor",
                    BinOp::Ampersand(_) => "band",
                    BinOp::Pipe(_) => "bor",
                    BinOp::Tilde(_) => "bxor",
                    BinOp::DoubleLessThan(_) => "lshift",
                    BinOp::DoubleGreaterThan(_) => "rshift",
                    _ => return Expression::BinaryOperator { lhs, binop, rhs },
                };
                // Indentation before, and the line's end after, stay outside the new call;
                // what followed the operator stays after it.
                let (lead, lhs) = split_leading(*lhs);
                let (lhs, between) = split_trailing(lhs);
                let (rhs, trail) = split_trailing(*rhs);
                let after_op: Vec<Token> = binop.token().trailing_trivia().cloned().collect();
                let mut arguments = Punctuated::new();
                if function == "floor" {
                    let lhs = parenthesized(lhs, or_space(keep(between)));
                    let slash = TokenReference::new(
                        vec![],
                        Token::new(TokenType::Symbol {
                            symbol: Symbol::Slash,
                        }),
                        after_op,
                    );
                    arguments.push(Pair::End(Expression::BinaryOperator {
                        lhs: Box::new(lhs),
                        binop: BinOp::Slash(slash),
                        rhs: Box::new(parenthesized(rhs, vec![])),
                    }));
                    call("math", function, arguments, lead, trail)
                } else {
                    let (lhs, _) = split_trailing(lhs);
                    let comma = [keep(between), after_op].concat();
                    arguments.push(Pair::Punctuated(lhs, symbol(Symbol::Comma, comma)));
                    arguments.push(Pair::End(rhs));
                    call("bit32", function, arguments, lead, trail)
                }
            }
            Expression::UnaryOperator {
                unop: UnOp::Tilde(token),
                expression,
            } => {
                let lead: Vec<Token> = token.leading_trivia().cloned().collect();
                let (expression, trail) = split_trailing(*expression);
                let mut arguments = Punctuated::new();
                arguments.push(Pair::End(expression));
                call("bit32", "bnot", arguments, lead, trail)
            }
            other => other,
        }
    }

    fn visit_local_assignment_end(&mut self, node: LocalAssignment) -> LocalAssignment {
        // Lua 5.2 has no <const> (only a promise) nor <close> (a plain local here).
        let count = node.attributes().count();
        if node.attributes().any(|a| a.is_some()) {
            node.with_attributes(vec![None; count])
        } else {
            node
        }
    }
}

/// Trivia worth keeping where it is: line breaks and comments (spaces can go).
fn keep(trivia: Vec<Token>) -> Vec<Token> {
    let plain = trivia.iter().all(|t| {
        matches!(t.token_type(), TokenType::Whitespace { characters } if !characters.contains('\n'))
    });
    if plain { Vec::new() } else { trivia }
}

fn or_space(trivia: Vec<Token>) -> Vec<Token> {
    if trivia.is_empty() {
        vec![space()]
    } else {
        trivia
    }
}

fn without_leading(token: &TokenReference) -> (Vec<Token>, TokenReference) {
    let lead = token.leading_trivia().cloned().collect();
    let token = TokenReference::new(
        vec![],
        token.token().clone(),
        token.trailing_trivia().cloned().collect(),
    );
    (lead, token)
}

fn without_trailing(token: &TokenReference) -> (TokenReference, Vec<Token>) {
    let trail = token.trailing_trivia().cloned().collect();
    let token = TokenReference::new(
        token.leading_trivia().cloned().collect(),
        token.token().clone(),
        vec![],
    );
    (token, trail)
}

/// What comes before an expression's first token, taken off it (for the usual shapes).
fn split_leading(expression: Expression) -> (Vec<Token>, Expression) {
    match expression {
        Expression::Number(t) => {
            let (lead, t) = without_leading(&t);
            (lead, Expression::Number(t))
        }
        Expression::String(t) => {
            let (lead, t) = without_leading(&t);
            (lead, Expression::String(t))
        }
        Expression::Symbol(t) => {
            let (lead, t) = without_leading(&t);
            (lead, Expression::Symbol(t))
        }
        Expression::Var(Var::Name(t)) => {
            let (lead, t) = without_leading(&t);
            (lead, Expression::Var(Var::Name(t)))
        }
        Expression::Parentheses {
            contained,
            expression,
        } => {
            let (open, close) = contained.tokens();
            let (lead, open) = without_leading(open);
            let contained = ContainedSpan::new(open, close.clone());
            (
                lead,
                Expression::Parentheses {
                    contained,
                    expression,
                },
            )
        }
        Expression::FunctionCall(call) => match call.prefix() {
            Prefix::Name(t) => {
                let (lead, t) = without_leading(t);
                let suffixes = call.suffixes().cloned().collect();
                (
                    lead,
                    Expression::FunctionCall(
                        FunctionCall::new(Prefix::Name(t)).with_suffixes(suffixes),
                    ),
                )
            }
            _ => (Vec::new(), Expression::FunctionCall(call)),
        },
        other => (Vec::new(), other),
    }
}

/// What comes after an expression's last token, taken off it (for the usual shapes).
fn split_trailing(expression: Expression) -> (Expression, Vec<Token>) {
    match expression {
        Expression::Number(t) => {
            let (t, trail) = without_trailing(&t);
            (Expression::Number(t), trail)
        }
        Expression::String(t) => {
            let (t, trail) = without_trailing(&t);
            (Expression::String(t), trail)
        }
        Expression::Symbol(t) => {
            let (t, trail) = without_trailing(&t);
            (Expression::Symbol(t), trail)
        }
        Expression::Var(Var::Name(t)) => {
            let (t, trail) = without_trailing(&t);
            (Expression::Var(Var::Name(t)), trail)
        }
        Expression::Parentheses {
            contained,
            expression,
        } => {
            let (open, close) = contained.tokens();
            let (close, trail) = without_trailing(close);
            let contained = ContainedSpan::new(open.clone(), close);
            (
                Expression::Parentheses {
                    contained,
                    expression,
                },
                trail,
            )
        }
        Expression::FunctionCall(call) => {
            let mut suffixes: Vec<Suffix> = call.suffixes().cloned().collect();
            if let Some(Suffix::Call(Call::AnonymousCall(args))) = suffixes.last()
                && let FunctionArgs::Parentheses {
                    parentheses,
                    arguments,
                } = args.as_ref()
            {
                let (open, close) = parentheses.tokens();
                let (close, trail) = without_trailing(close);
                let last = Suffix::Call(Call::AnonymousCall(Box::new(FunctionArgs::Parentheses {
                    parentheses: ContainedSpan::new(open.clone(), close),
                    arguments: arguments.clone(),
                })));
                suffixes.pop();
                suffixes.push(last);
                return (
                    Expression::FunctionCall(
                        FunctionCall::new(call.prefix().clone()).with_suffixes(suffixes),
                    ),
                    trail,
                );
            }
            (Expression::FunctionCall(call), Vec::new())
        }
        other => (other, Vec::new()),
    }
}

fn space() -> Token {
    Token::new(TokenType::Whitespace {
        characters: " ".into(),
    })
}

fn symbol(symbol: Symbol, trailing: Vec<Token>) -> TokenReference {
    TokenReference::new(vec![], Token::new(TokenType::Symbol { symbol }), trailing)
}

fn name(text: &str) -> TokenReference {
    TokenReference::new(
        vec![],
        Token::new(TokenType::Identifier {
            identifier: text.into(),
        }),
        vec![],
    )
}

fn parenthesized(expression: Expression, trail: Vec<Token>) -> Expression {
    Expression::Parentheses {
        contained: ContainedSpan::new(
            symbol(Symbol::LeftParen, vec![]),
            symbol(Symbol::RightParen, trail),
        ),
        expression: Box::new(expression),
    }
}

/// `library.function(arguments)`, with `lead` before it and `trail` after it.
fn call(
    library: &str,
    function: &str,
    arguments: Punctuated<Expression>,
    lead: Vec<Token>,
    trail: Vec<Token>,
) -> Expression {
    let library = TokenReference::new(
        lead,
        Token::new(TokenType::Identifier {
            identifier: library.into(),
        }),
        vec![],
    );
    Expression::FunctionCall(FunctionCall::new(Prefix::Name(library)).with_suffixes(vec![
        Suffix::Index(Index::Dot {
            dot: symbol(Symbol::Dot, vec![]),
            name: name(function),
        }),
        Suffix::Call(Call::AnonymousCall(Box::new(FunctionArgs::Parentheses {
            parentheses: ContainedSpan::new(
                symbol(Symbol::LeftParen, vec![]),
                symbol(Symbol::RightParen, trail),
            ),
            arguments,
        }))),
    ]))
}

/// full_moon's messages, a little friendlier: "unexpected token `)`, expected an expression".
fn tidy(message: &str) -> String {
    let message = message.trim();
    let mut chars = message.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Syntax error".to_owned(),
    }
}

/// Packs the mod into `thunderstore/dist/<Team>-<Name>-<Version>.zip`, its scripts
/// rewritten for the runtime (see [`to_runtime`]). Returns its path.
pub fn pack(dir: &Path, on_line: &dyn Fn(String)) -> Result<PathBuf, String> {
    scripts::pack(dir, on_line, &|relative, bytes| {
        if relative.ends_with(".lua")
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(converted) = to_runtime(text)
        {
            return converted.into_bytes();
        }
        bytes
    })
}

// --- In the game ---

/// The licenses of what the Lua runtime ships (MoonSharp).
pub const NOTICES: &str = include_str!("../../lua/THIRD-PARTY-LICENSES.txt");

/// Puts the launcher's copy of the Lua runtime into a profile (or updates it), with
/// MoonSharp's license notice.
pub fn add_runtime(profile_dir: &Path) -> Result<(), String> {
    let dir = scripts::runtime_dir(profile_dir, RUNTIME);
    fs::create_dir_all(&dir).map_err(|e| format!("Couldn't add the Lua runtime: {e}"))?;
    scripts::write_notices(&dir, NOTICES)
        .map_err(|e| format!("Couldn't add the Lua runtime: {e}"))?;
    for (name, bytes) in [
        ("TotosModLoader.Lua.dll", RUNTIME_DLL),
        ("MoonSharp.Interpreter.dll", MOONSHARP_DLL),
    ] {
        let path = dir.join(name);
        if fs::read(&path).is_ok_and(|now| now == bytes) {
            continue;
        }
        fs::write(&path, bytes).map_err(|e| format!("Couldn't add the Lua runtime: {e}"))?;
    }
    Ok(())
}

/// Copies a saved file into the test profile's copy of the mod (see [`scripts::mirror`]).
/// Scripts go in as the runtime reads them (Lua 5.4 → 5.2); one that doesn't parse goes
/// as it is, so the game's log says what's wrong with it.
pub fn mirror(profile_dir: &Path, installed_as: &str, relative: &str, text: &str) -> bool {
    scripts::mirror(
        profile_dir,
        installed_as,
        relative,
        text,
        ENTRY,
        &|relative, text| {
            if relative.ends_with(".lua") {
                to_runtime(text).unwrap_or_else(|_| text.to_owned())
            } else {
                text.to_owned()
            }
        },
    )
}

// --- Suggestions in the editor ---

pub const API: &[ApiFunction] = &[
    ApiFunction {
        name: "log",
        signature: "log(...)",
        doc: "Writes to the game's log (the Game log panel). print() does the same.",
    },
    ApiFunction {
        name: "warn",
        signature: "warn(...)",
        doc: "Writes a warning to the game's log.",
    },
    ApiFunction {
        name: "on_update",
        signature: "on_update(function(dt) … end)",
        doc: "Runs the function every frame. dt is the seconds since the last frame.",
    },
    ApiFunction {
        name: "on_scene",
        signature: "on_scene(function(name) … end)",
        doc: "Runs the function each time a scene (a room, a menu) finishes loading.",
    },
    ApiFunction {
        name: "on_key",
        signature: "on_key(\"F5\", function() … end)",
        doc: "Runs the function when a key is pressed: \"F5\", \"Space\", \"A\", \"1\", \"LeftShift\"…",
    },
    ApiFunction {
        name: "later",
        signature: "later(seconds, function() … end)",
        doc: "Runs the function once, after that many seconds (real seconds, even while the game is paused).",
    },
    ApiFunction {
        name: "find",
        signature: "find(path)  ·  find(scene, path)",
        doc: "The game object at a path, like the live editor shows it (\"_UIManager/UICanvas\"), or nil. With a scene (\"DontDestroyOnLoad\" for objects kept between scenes), looks only there.",
    },
    ApiFunction {
        name: "component",
        signature: "component(object, \"Text\")  ·  component(object, \"Image\", 2)",
        doc: "One of the object's components, by class name (short or full); the number picks the second, third… of that class.",
    },
    ApiFunction {
        name: "get",
        signature: "get(thing, \"name\")",
        doc: "Reads any field or property of an object, component or class, private ones too.",
    },
    ApiFunction {
        name: "set",
        signature: "set(thing, \"name\", value)",
        doc: "Changes any field or property, private ones too. Lua values become the right kind: {x, y} a vector, \"Overlay\" an enum value…",
    },
    ApiFunction {
        name: "class",
        signature: "class(\"HeroController\")",
        doc: "One of the game's (or Unity's) classes, for its static members: class(\"Time\").timeScale = 0.5",
    },
    ApiFunction {
        name: "asset",
        signature: "asset(\"Sprite\", \"name\")",
        doc: "A sprite, font, sound… the game has loaded, by name, or nil.",
    },
    ApiFunction {
        name: "make",
        signature: "make(kind, parent, name)",
        doc: "A new interface element: \"canvas\" (needs no parent), \"panel\", \"text\", \"image\", \"button\" or \"empty\". It goes away when the mod starts again.",
    },
    ApiFunction {
        name: "when",
        signature: "when(scene, path, function(object) … end)",
        doc: "Runs the function once each time an object at that path appears.",
    },
    ApiFunction {
        name: "every",
        signature: "every(scene, path, function(object) … end)",
        doc: "Runs the function every frame while the object is there, for values the game keeps changing back.",
    },
    ApiFunction {
        name: "before",
        signature: "before(\"Class.Method\", function(self, args) … end)",
        doc: "Runs before one of the game's methods. args[1], args[2]… are its arguments (change them to change what it gets). return false skips the game's method; return false, value also gives its result.",
    },
    ApiFunction {
        name: "after",
        signature: "after(\"Class.Method\", function(self, args, result) … end)",
        doc: "Runs after one of the game's methods. Return a value to replace its result.",
    },
    ApiFunction {
        name: "setting",
        signature: "setting(\"Name\", default, \"what it does\")",
        doc: "A setting players can change in the mod's config file (Mod settings in the launcher). Returns its value; the default is a number, true/false or text.",
    },
    ApiFunction {
        name: "vec2",
        signature: "vec2(x, y)",
        doc: "A Vector2.",
    },
    ApiFunction {
        name: "vec3",
        signature: "vec3(x, y, z)",
        doc: "A Vector3. Positions are copies: set the whole value (transform.position = vec3(…)).",
    },
    ApiFunction {
        name: "vec4",
        signature: "vec4(x, y, z, w)",
        doc: "A Vector4.",
    },
    ApiFunction {
        name: "color",
        signature: "color(r, g, b, a)",
        doc: "A color, each part from 0 to 1 (a, the opacity, is 1 if left out).",
    },
    ApiFunction {
        name: "rotation",
        signature: "rotation(x, y, z)",
        doc: "A rotation from angles in degrees.",
    },
    ApiFunction {
        name: "rect",
        signature: "rect(x, y, width, height)",
        doc: "A Rect.",
    },
    ApiFunction {
        name: "start",
        signature: "start(function() … wait(2) … end)",
        doc: "Runs the function alongside the game, so it can wait(seconds) or wait_until(condition) in between steps.",
    },
    ApiFunction {
        name: "wait",
        signature: "wait(seconds)",
        doc: "Inside start(): pauses for that many real seconds (no number: until the next frame).",
    },
    ApiFunction {
        name: "wait_until",
        signature: "wait_until(function() return … end)",
        doc: "Inside start(): pauses until the function returns true (checked every frame).",
    },
    ApiFunction {
        name: "new",
        signature: "new(\"Class\", …)",
        doc: "A new object of one of the game's (or Unity's, or .NET's) classes, made with the values given: new(\"UnityEngine.GameObject\", \"My object\").",
    },
    ApiFunction {
        name: "typeof",
        signature: "typeof(\"Class\")",
        doc: "The class itself (a System.Type), for C# methods that ask for one.",
    },
    ApiFunction {
        name: "add_component",
        signature: "add_component(object, \"Class\")",
        doc: "Adds a component to a game object and returns it: add_component(object, \"UnityEngine.UI.Image\").",
    },
    ApiFunction {
        name: "listen",
        signature: "listen(button.onClick, function() … end)",
        doc: "Runs the function when one of the game's events fires (a button's onClick, a slider's onValueChanged…). It stops listening when the mod starts again.",
    },
    ApiFunction {
        name: "delegate",
        signature: "delegate(\"Class\", function(…) … end)",
        doc: "The function as a C# delegate of that type, for C# that asks for one. Usually not needed: Lua functions go where C# expects a delegate by themselves.",
    },
    ApiFunction {
        name: "mod",
        signature: "mod.name  ·  mod.folder",
        doc: "This mod's name, and the folder its files are in (for io.open and friends).",
    },
];

/// The documentation shown for a suggestion: its signature, then what it does.
pub fn details(name: &str) -> Option<String> {
    API.iter()
        .find(|f| f.name == name)
        .map(|f| format!("{}\n\n{}", f.signature, f.doc))
}

// --- The game's classes, for suggestions ---

/// Where the runtime lists the game's classes, in a profile's BepInEx folder (shared/Symbols.cs).
pub const SYMBOLS_FILE: &str = "cache/lua-symbols.json";

/// Suggestions at a position (0-based line, UTF-16 column). None when nothing fits,
/// so the editor offers the file's own words instead.
pub fn complete(
    text: &str,
    line: u32,
    character: u32,
    symbols: Option<&Symbols>,
) -> Option<Vec<Suggestion>> {
    let (upto, before) = split_at(text, line, character)?;
    let word_len: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    let word = &before[before.len() - word_len..];
    let head = &before[..before.len() - word_len];
    if let Some((call, inside)) = in_string(head) {
        let list = in_quotes(call, inside, word, symbols?);
        return (!list.is_empty()).then_some(list);
    }
    if let Some((receiver, colon)) = receiver(head) {
        if receiver == "mod" {
            return Some(vec![
                field("name", "mod.name: this mod's name"),
                field("folder", "mod.folder: the folder this mod's files are in"),
            ]);
        }
        let symbols = symbols?;
        let (class, statics) = infer(upto, &receiver)?;
        let list = members(symbols, &class, statics, colon, word);
        return (!list.is_empty()).then_some(list);
    }
    Some(general())
}

/// The runtime's functions, then Lua's own words.
fn general() -> Vec<Suggestion> {
    const LUA: &[&str] = &[
        "and",
        "break",
        "do",
        "else",
        "elseif",
        "end",
        "false",
        "for",
        "function",
        "goto",
        "if",
        "in",
        "local",
        "nil",
        "not",
        "or",
        "repeat",
        "return",
        "then",
        "true",
        "until",
        "while",
        "print",
        "pairs",
        "ipairs",
        "tostring",
        "tonumber",
        "type",
        "require",
        "pcall",
        "error",
        "select",
        "string",
        "table",
        "math",
        "coroutine",
        "io",
        "os",
        "utf8",
        "bit32",
    ];
    API.iter()
        .map(|f| {
            let kind = if f.name == "mod" { 6 } else { 3 };
            (f.name.to_owned(), kind, f.name.to_owned(), details(f.name))
        })
        .chain(
            LUA.iter()
                .map(|w| ((*w).to_owned(), 14, (*w).to_owned(), None)),
        )
        .collect()
}

/// If the line ends inside a string: the code before its opening quote, and the
/// string's text so far.
fn in_string(head: &str) -> Option<(&str, &str)> {
    let mut open: Option<(usize, char)> = None;
    let mut escaped = false;
    for (i, c) in head.char_indices() {
        match open {
            Some((_, quote)) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == quote {
                    open = None;
                }
            }
            None if c == '"' || c == '\'' => open = Some((i, c)),
            None if c == '-' && head[i..].starts_with("--") => return None,
            None => {}
        }
    }
    open.map(|(i, _)| (&head[..i], &head[i + 1..]))
}

/// Inside a string: class names for class("…"), components for component(go, "…"),
/// "Class.Method" for before("…") and after("…").
fn in_quotes(call: &str, inside: &str, word: &str, symbols: &Symbols) -> Vec<Suggestion> {
    let Some((function, argument)) = open_call(call) else {
        return Vec::new();
    };
    match (function, argument) {
        ("class" | "new" | "typeof" | "delegate" | "asset", 1) => {
            classes(symbols, inside, word, false)
        }
        ("component" | "add_component", 2) => classes(symbols, inside, word, true),
        ("before" | "after", 1) => match inside.rfind('.') {
            Some(dot) if symbols.find(&inside[..dot]).is_some() => {
                hookable(symbols, &inside[..dot], word)
            }
            _ => classes(symbols, inside, word, false),
        },
        _ => Vec::new(),
    }
}

/// What's before `.` or `:` at the end of `head`: a name, or a call like class("T").
/// Also says whether it's `:` (a method call).
fn receiver(head: &str) -> Option<(String, bool)> {
    let colon = head.ends_with(':');
    if !colon && !head.ends_with('.') {
        return None;
    }
    let before = &head[..head.len() - 1];
    if before.ends_with(')') {
        // class("T").… : the call itself.
        let mut depth = 0;
        for (i, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        let start = before[..i]
                            .char_indices()
                            .rev()
                            .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
                            .last()
                            .map_or(i, |(j, _)| j);
                        return Some((before[start..].to_owned(), colon));
                    }
                }
                _ => {}
            }
        }
        return None;
    }
    let name_len: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    let name = &before[before.len() - name_len..];
    // a.b.… : what a.b is isn't known.
    let chained = before[..before.len() - name_len].ends_with(['.', ':']);
    (!name.is_empty() && !chained && !name.starts_with(|c: char| c.is_ascii_digit()))
        .then(|| (name.to_owned(), colon))
}

/// The class a name (or call) holds, and whether it's the class itself (static members).
fn infer(upto: &str, receiver: &str) -> Option<(String, bool)> {
    if receiver.contains('(') {
        return from_call(receiver);
    }
    if receiver == "self" {
        // Inside before("Class.Method", function(self, …)): self is a Class.
        let at = ["before(", "after("]
            .iter()
            .filter_map(|f| upto.rfind(f).map(|i| i + f.len()))
            .max()?;
        let target = first_string(&upto[at..])?;
        let dot = target.rfind('.')?;
        return Some((target[..dot].to_owned(), false));
    }
    // The last `name = …` before the cursor.
    let mut end = upto.len();
    while let Some(i) = upto[..end].rfind(receiver) {
        let after = &upto[i + receiver.len()..];
        let boundary = upto[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let assigned = after
            .trim_start_matches([' ', '\t'])
            .strip_prefix('=')
            .filter(|rest| !rest.starts_with('='));
        if boundary && let Some(rest) = assigned {
            let line = rest.lines().next().unwrap_or("").trim();
            return from_call(line);
        }
        end = i;
    }
    None
}

/// The class a call gives: class("T") (the class), component(x, "T"), new("T"…),
/// add_component(x, "T"), find(…) or make(…) (a GameObject).
fn from_call(call: &str) -> Option<(String, bool)> {
    let name_end = call.find('(')?;
    let args = &call[name_end + 1..];
    match &call[..name_end] {
        "class" => Some((first_string(args)?, true)),
        "new" | "typeof" => Some((first_string(args)?, false)),
        "component" | "add_component" => {
            let comma = args.find(',')?;
            Some((first_string(&args[comma + 1..])?, false))
        }
        "find" | "make" => Some(("UnityEngine.GameObject".to_owned(), false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_syntax_errors_with_their_line() {
        assert!(check("local x = 1\nlog(x)\n").is_empty());
        // Lua 5.2's goto, which the runtime understands.
        assert!(check("goto done\n::done::\n").is_empty());
        let errors = check("log(\"hi\")\nlocal x = \nif x then\n");
        assert!(!errors.is_empty());
        assert!(errors[0].line >= 2, "{errors:?}");
        assert!(errors[0].message.chars().next().unwrap().is_uppercase());
    }

    #[test]
    fn makes_and_packs_a_project() {
        let dir = std::env::temp_dir().join(format!("lua-project-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        create(&dir, "My_Mod", "Me", "Does \"things\".").unwrap();
        assert_eq!(
            scripts::Language::detect(&dir),
            Some(scripts::Language::Lua)
        );
        assert!(check(&fs::read_to_string(dir.join(ENTRY)).unwrap()).is_empty());
        let toml = scripts::read_toml(&dir).package;
        assert_eq!(
            (toml.name.as_str(), toml.namespace.as_str()),
            ("My_Mod", "Me")
        );
        assert_eq!(toml.description, "Does \"things\".");
        assert_eq!(
            toml.dependencies.get(RUNTIME).map(String::as_str),
            Some(RUNTIME_VERSION)
        );

        fs::create_dir_all(dir.join("LiveEdits")).unwrap();
        fs::write(dir.join("LiveEdits/edits.json"), "{}").unwrap();
        fs::write(dir.join("LiveEdits/live_edits.lua"), "-- edits").unwrap();
        fs::write(dir.join("helpers.lua"), "return {}").unwrap();
        assert_eq!(
            scripts::package_files(&dir),
            ["LiveEdits/live_edits.lua", "helpers.lua", "main.lua"]
        );

        let zip_path = pack(&dir, &|_| {}).unwrap();
        assert!(zip_path.ends_with("Me-My_Mod-0.1.0.zip"));
        let mut archive = zip::ZipArchive::new(fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "README.md",
                "icon.png",
                "manifest.json",
                "plugins/LiveEdits/live_edits.lua",
                "plugins/helpers.lua",
                "plugins/main.lua"
            ]
        );
        let manifest: serde_json::Value =
            serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        assert_eq!(manifest["name"], "My_Mod");
        assert_eq!(manifest["version_number"], "0.1.0");
        let deps = manifest["dependencies"].as_array().unwrap();
        assert!(
            deps.iter()
                .any(|d| d == format!("{RUNTIME}-{RUNTIME_VERSION}").as_str())
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mirrors_saved_scripts_into_the_test_profile() {
        let profile = std::env::temp_dir().join(format!("lua-mirror-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        // Not installed there yet: nothing happens.
        assert!(!mirror(&profile, "Me-My_Mod", "main.lua", "log(1)"));
        let installed = profile.join("BepInEx/plugins/Me-My_Mod");
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join(ENTRY), "log(0)").unwrap();
        assert!(mirror(&profile, "Me-My_Mod", "main.lua", "log(1)"));
        assert!(mirror(&profile, "Me-My_Mod", "lib/util.lua", "return {}"));
        assert!(!mirror(
            &profile,
            "Me-My_Mod",
            "thunderstore/thunderstore.toml",
            ""
        ));
        assert_eq!(fs::read_to_string(installed.join(ENTRY)).unwrap(), "log(1)");
        assert!(installed.join("lib/util.lua").is_file());
        add_runtime(&profile).unwrap();
        assert_eq!(
            fs::read(scripts::runtime_dir(&profile, RUNTIME).join("MoonSharp.Interpreter.dll"))
                .unwrap(),
            MOONSHARP_DLL
        );
        // MoonSharp's license goes with it.
        assert_eq!(
            fs::read_to_string(scripts::runtime_dir(&profile, RUNTIME).join(scripts::NOTICES_FILE))
                .unwrap(),
            NOTICES
        );
        fs::remove_dir_all(&profile).unwrap();
    }

    fn labels(text: &str) -> Vec<String> {
        let symbols = scripts::symbols_for_tests();
        let lines: Vec<&str> = text.split('\n').collect();
        let line = lines.len() as u32 - 1;
        let character = lines.last().unwrap().encode_utf16().count() as u32;
        complete(text, line, character, Some(&symbols))
            .unwrap_or_default()
            .into_iter()
            .map(|s| s.0)
            .collect()
    }

    #[test]
    fn suggests_the_games_classes_and_members_where_they_fit() {
        assert!(labels("before(\"Hero").contains(&"HeroController".to_owned()));
        assert_eq!(labels("before(\"HeroController.Ta"), ["TakeDamage"]);
        assert!(labels("after('HeroController.").contains(&"new".to_owned()));
        assert_eq!(labels("local t = component(go, \"Te"), ["Text"]);
        assert_eq!(labels("class(\"UnityEngine.UI.T"), ["Text"]);
        assert!(labels("class(\"Unity").contains(&"UnityEngine".to_owned()));
        // self in a hook is the hooked class, members of its base classes included.
        let hook = "before(\"HeroController.TakeDamage\", function(self, args)\n    self.";
        let found = labels(hook);
        assert!(
            found.contains(&"hp".to_owned()) && found.contains(&"gameObject".to_owned()),
            "{found:?}"
        );
        assert!(
            !found.contains(&"instance".to_owned()),
            "statics aren't on an object"
        );
        assert_eq!(labels("local go = find(\"Hud\")\ngo:Se"), ["SetActive"]);
        assert_eq!(labels("class(\"UnityEngine.Time\").ti"), ["timeScale"]);
        assert_eq!(labels("local T = class(\"Time\")\nT.t"), ["timeScale"]);
        assert_eq!(
            labels("local text = component(go, \"UnityEngine.UI.Text\")\ntext.te"),
            ["text"]
        );
        assert_eq!(labels("mod."), ["name", "folder"]);
        // The runtime's functions anywhere else; nothing inside other strings or comments.
        assert!(labels("on_").contains(&"on_update".to_owned()));
        assert!(labels("log(\"Hero").is_empty());
        assert!(labels("-- before(\"Hero").contains(&"on_update".to_owned()));
        // Unknown objects: the editor offers the file's words instead.
        let symbols = scripts::symbols_for_tests();
        assert!(complete("thing.x", 0, 7, Some(&symbols)).is_none());
    }

    #[test]
    fn rewrites_newer_lua_for_the_runtime_keeping_lines() {
        let source = "local a <const> = 7 // 2\nlocal b = x & 0xFF | y << 2\nlocal c = ~m ~ n >> 1\nlocal d = a +\n    b // (c - 1)\nreturn 1 + 2\n";
        let lua = to_runtime(source).unwrap();
        assert_eq!(lua.lines().count(), source.lines().count(), "{lua}");
        let lines: Vec<&str> = lua.lines().collect();
        assert_eq!(lines[0], "local a = math.floor((7) / (2))", "{lua}");
        assert_eq!(
            lines[1], "local b = bit32.bor(bit32.band(x, 0xFF), bit32.lshift(y, 2))",
            "{lua}"
        );
        assert_eq!(
            lines[2], "local c = bit32.bxor(bit32.bnot(m), bit32.rshift(n, 1))",
            "{lua}"
        );
        assert_eq!(lines[4], "    math.floor((b) / ((c - 1)))", "{lua}");
        assert_eq!(lines[5], "return 1 + 2");
        // A comment between the parts stays, and so do the lines.
        let commented = "local e = f(1) -- why\n    // 2\nlog(e)\n";
        let lua = to_runtime(commented).unwrap();
        assert_eq!(lua.lines().count(), 3, "{lua}");
        assert!(check(&lua).is_empty(), "{lua}");
        // What comes out is Lua 5.2, and plain Lua comes out as it went in.
        assert!(check(&lua).is_empty(), "{lua}");
        assert_eq!(to_runtime("log(1)\n").unwrap(), "log(1)\n");
        assert!(to_runtime("local = 1").is_err());
    }

    #[test]
    fn every_function_is_documented_once() {
        let mut names: Vec<&str> = API.iter().map(|f| f.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), API.len());
        assert!(details("before").unwrap().contains("return false"));
    }
}
