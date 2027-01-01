use std::{collections::BTreeMap, ops::Range};

pub const A_ROW: &str = "a row";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub file: String,
    pub table: String,
    pub columns: Vec<Column>,
    pub statement: String,
    pub spelled_at: (String, usize),
}

#[derive(Debug, Default)]
pub struct Found {
    pub writes: Vec<Write>,
    pub unread: Vec<String>,
}

pub type Tables = BTreeMap<String, Vec<String>>;

const UNKNOWN: char = '\u{0}';

const READS_SQL_FROM_ELSEWHERE: [&str; 6] = [
    "QueryBuilder",
    "include_str",
    "query_file",
    "query_file_as",
    "query_file_scalar",
    "query_file_unchecked",
];

#[derive(Clone, Debug)]
enum Rust {
    Text { value: String, at: (String, usize) },
    Word(String),
    Mark(char),
    Group(Vec<Rust>),
}

struct Arm {
    takes: Option<Vec<String>>,
    gives: Vec<Rust>,
}

type Macros = BTreeMap<(String, String), Vec<Arm>>;

#[derive(Default)]
struct Unit {
    text: String,
    pieces: Vec<(usize, (String, usize))>,
}

impl Unit {
    fn add(&mut self, value: &str, at: &(String, usize)) {
        self.pieces.push((self.text.len(), at.clone()));
        self.text.push_str(value);
    }

    fn spelled_at(&self, offset: usize) -> (String, usize) {
        let (start, (file, at)) = self
            .pieces
            .iter()
            .rev()
            .find(|(start, _)| *start <= offset)
            .unwrap();
        (file.clone(), at + offset - start)
    }
}

pub fn writes_in(sources: &BTreeMap<String, String>) -> Found {
    let trees: BTreeMap<&String, Vec<Rust>> = sources
        .iter()
        .map(|(file, text)| (file, rust(file, text)))
        .collect();
    let mut macros = Macros::new();
    for (file, tree) in &trees {
        define(file, tree, &mut macros);
    }
    let mut found = Found {
        unread: macros_of_many_rules(&macros),
        ..Found::default()
    };
    for (file, tree) in trees {
        let mut reader = Reader {
            macros: &macros,
            units: Vec::new(),
            unread: Vec::new(),
        };
        reader.walk(tree.as_slice(), file);
        found.unread.extend(
            reader
                .unread
                .into_iter()
                .map(|word| format!("{file}: {word} takes SQL this check does not see")),
        );
        for unit in reader.units {
            match statements(&unit.text) {
                Ok(read) => found.writes.extend(read.into_iter().map(|one| Write {
                    file: file.clone(),
                    table: one.table,
                    columns: one.columns,
                    statement: one.statement,
                    spelled_at: unit.spelled_at(one.at),
                })),
                Err(why) => found.unread.push(format!(
                    "{file}: {why}: {}",
                    flat(&unit.text.replace(UNKNOWN, "?"))
                )),
            }
        }
    }
    found
}

fn rust(file: &str, text: &str) -> Vec<Rust> {
    let characters: Vec<(usize, char)> = text.char_indices().collect();
    let mut open: Vec<Vec<Rust>> = vec![Vec::new()];
    let mut at = 0;
    let see = |at: usize| characters.get(at).map(|(_, character)| *character);
    while let Some(character) = see(at) {
        let start = characters[at].0;
        let last = open.last_mut().unwrap();
        match character {
            '/' if see(at + 1) == Some('/') => {
                while see(at).is_some_and(|character| character != '\n') {
                    at += 1;
                }
            }
            '/' if see(at + 1) == Some('*') => {
                let mut depth = 0;
                loop {
                    match (see(at), see(at + 1)) {
                        (Some('/'), Some('*')) => {
                            depth += 1;
                            at += 2;
                        }
                        (Some('*'), Some('/')) => {
                            depth -= 1;
                            at += 2;
                        }
                        (None, _) => panic!("{file} ends in a comment"),
                        _ => at += 1,
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            '"' => {
                let mut value = String::new();
                at += 1;
                loop {
                    match see(at).unwrap_or_else(|| panic!("{file} ends in a string")) {
                        '"' => break,
                        '\\' => {
                            at += 1;
                            match see(at).unwrap() {
                                '\n' => {
                                    while see(at + 1).is_some_and(char::is_whitespace) {
                                        at += 1;
                                    }
                                }
                                'n' => value.push('\n'),
                                'r' => value.push('\r'),
                                't' => value.push('\t'),
                                'u' => {
                                    let from = at + 2;
                                    while see(at) != Some('}') {
                                        at += 1;
                                    }
                                    let digits: String = (from..at)
                                        .filter_map(see)
                                        .filter(|one| *one != '_')
                                        .collect();
                                    value.push(
                                        char::from_u32(u32::from_str_radix(&digits, 16).unwrap())
                                            .unwrap(),
                                    );
                                }
                                'x' => {
                                    let digits: String = (at + 1..at + 3).filter_map(see).collect();
                                    value
                                        .push(char::from(u8::from_str_radix(&digits, 16).unwrap()));
                                    at += 2;
                                }
                                escaped => value.push(escaped),
                            }
                        }
                        other => value.push(other),
                    }
                    at += 1;
                }
                at += 1;
                last.push(Rust::Text {
                    value,
                    at: (file.to_owned(), start),
                });
            }
            '\'' => {
                if see(at + 1) == Some('\\') {
                    at += 3;
                    while see(at) != Some('\'') {
                        at += 1;
                    }
                    at += 1;
                } else if see(at + 2) == Some('\'') {
                    at += 3;
                } else {
                    at += 1;
                }
            }
            '(' | '[' | '{' => {
                open.push(Vec::new());
                at += 1;
            }
            ')' | ']' | '}' => {
                let group = open.pop().unwrap();
                open.last_mut()
                    .unwrap_or_else(|| panic!("{file} closes what it did not open"))
                    .push(Rust::Group(group));
                at += 1;
            }
            _ if character.is_alphanumeric() || character == '_' => {
                let mut word = String::new();
                while let Some(character) =
                    see(at).filter(|one| one.is_alphanumeric() || *one == '_')
                {
                    word.push(character);
                    at += 1;
                }
                let mut hashes = 0;
                while see(at + hashes) == Some('#') {
                    hashes += 1;
                }
                if ["r", "br", "cr"].contains(&word.as_str()) && see(at + hashes) == Some('"') {
                    let from = at + hashes + 1;
                    let mut to = from;
                    while !(see(to).unwrap() == '"'
                        && (1..=hashes).all(|hash| see(to + hash) == Some('#')))
                    {
                        to += 1;
                    }
                    last.push(Rust::Text {
                        value: (from..to).filter_map(see).collect(),
                        at: (file.to_owned(), start),
                    });
                    at = to + hashes + 1;
                } else {
                    last.push(Rust::Word(word));
                }
            }
            _ => {
                if !character.is_whitespace() {
                    last.push(Rust::Mark(character));
                }
                at += 1;
            }
        }
    }
    assert_eq!(open.len(), 1, "{file} leaves something open");
    open.pop().unwrap()
}

fn define(file: &str, tree: &[Rust], macros: &mut Macros) {
    for (at, token) in tree.iter().enumerate() {
        if let Rust::Group(inside) = token {
            define(file, inside, macros);
        }
        let Some(
            [
                Rust::Word(keyword),
                Rust::Mark('!'),
                Rust::Word(name),
                Rust::Group(rules),
            ],
        ) = tree.get(at..at + 4)
        else {
            continue;
        };
        if keyword != "macro_rules" {
            continue;
        }
        let arms = macros.entry((file.to_owned(), name.clone())).or_default();
        for rule in rules.split(|token| matches!(token, Rust::Mark(';'))) {
            if let [
                Rust::Group(takes),
                Rust::Mark('='),
                Rust::Mark('>'),
                Rust::Group(gives),
            ] = rule
            {
                arms.push(Arm {
                    takes: parameters(takes),
                    gives: gives.clone(),
                });
            } else {
                assert!(rule.is_empty(), "{file}: {name} has a rule of another form");
            }
        }
    }
}

fn macros_of_many_rules(macros: &Macros) -> Vec<String> {
    let mut rules: BTreeMap<&str, Vec<(&str, &Arm)>> = BTreeMap::new();
    for ((file, name), arms) in macros {
        rules
            .entry(name)
            .or_default()
            .extend(arms.iter().map(|arm| (file.as_str(), arm)));
    }
    rules
        .into_iter()
        .filter(|(_, rules)| rules.len() > 1)
        .filter(|(_, rules)| rules.iter().any(|(_, arm)| holds_text(&arm.gives)))
        .map(|(name, rules)| {
            format!(
                "{}: {name}! holds text and has more than one rule",
                rules[0].0
            )
        })
        .collect()
}

fn holds_text(tree: &[Rust]) -> bool {
    tree.iter().any(|token| match token {
        Rust::Text { .. } => true,
        Rust::Group(inside) => holds_text(inside),
        Rust::Word(_) | Rust::Mark(_) => false,
    })
}

fn puts_in_constants_only(given: &[Rust]) -> bool {
    let [Rust::Text { value, .. }] = given else {
        return false;
    };
    value.split('{').skip(1).all(|after| {
        after.split_once('}').is_some_and(|(name, _)| {
            name.starts_with(|first: char| first.is_ascii_uppercase())
                && name
                    .chars()
                    .all(|one| one.is_ascii_uppercase() || one.is_ascii_digit() || one == '_')
        })
    })
}

fn parameters(takes: &[Rust]) -> Option<Vec<String>> {
    parted(takes)
        .into_iter()
        .map(|one| match one {
            [
                Rust::Mark('$'),
                Rust::Word(name),
                Rust::Mark(':'),
                Rust::Word(_),
            ] => Some(name.clone()),
            _ => None,
        })
        .collect()
}

fn parted(tokens: &[Rust]) -> Vec<&[Rust]> {
    let mut parts: Vec<&[Rust]> = tokens
        .split(|token| matches!(token, Rust::Mark(',')))
        .collect();
    if parts.last().is_some_and(|last| last.is_empty()) {
        parts.pop();
    }
    parts
}

fn filled(gives: &[Rust], given: &BTreeMap<&str, &[Rust]>) -> Vec<Rust> {
    let mut full = Vec::new();
    let mut at = 0;
    while let Some(token) = gives.get(at) {
        match (token, gives.get(at + 1)) {
            (Rust::Mark('$'), Some(Rust::Word(name))) if given.contains_key(name.as_str()) => {
                full.extend_from_slice(given[name.as_str()]);
                at += 1;
            }
            (Rust::Group(inside), _) => full.push(Rust::Group(filled(inside, given))),
            _ => full.push(token.clone()),
        }
        at += 1;
    }
    full
}

struct Reader<'m> {
    macros: &'m Macros,
    units: Vec<Unit>,
    unread: Vec<String>,
}

impl Reader<'_> {
    fn arms(&self, name: &str, file: &str) -> Option<(&String, &Vec<Arm>)> {
        let mut near = vec![file.to_owned()];
        let mut folder = file.trim_end_matches(".rs");
        while let Some((above, _)) = folder.rsplit_once('/') {
            near.push(format!("{above}.rs"));
            near.push(format!("{above}/mod.rs"));
            folder = above;
        }
        near.push("lib.rs".to_owned());
        near.into_iter()
            .find_map(|file| self.macros.get_key_value(&(file, name.to_owned())))
            .or_else(|| self.macros.iter().find(|((_, other), _)| other == name))
            .map(|((file, _), arms)| (file, arms))
    }

    fn expanded(&self, name: &str, given: &[Rust], file: &str) -> Option<(String, Vec<Rust>)> {
        let (home, arms) = self.arms(name, file)?;
        let parts = parted(given);
        let fitting = arms.iter().find_map(|arm| {
            arm.takes
                .as_ref()
                .filter(|takes| takes.len() == parts.len())
                .map(|takes| (takes, &arm.gives))
        });
        Some((
            home.clone(),
            match fitting {
                Some((takes, gives)) => filled(
                    gives,
                    &takes
                        .iter()
                        .map(String::as_str)
                        .zip(parts.iter().copied())
                        .collect(),
                ),
                None => arms
                    .iter()
                    .flat_map(|arm| arm.gives.iter())
                    .chain(given)
                    .cloned()
                    .collect(),
            },
        ))
    }

    fn walk(&mut self, tree: &[Rust], file: &str) {
        let mut at = 0;
        while let Some(token) = tree.get(at) {
            at += 1;
            match (token, tree.get(at), tree.get(at + 1)) {
                (Rust::Word(word), Some(Rust::Mark('!')), _) if word == "macro_rules" => at += 3,
                (Rust::Word(word), Some(Rust::Mark('!')), Some(Rust::Group(given)))
                    if word == "concat" =>
                {
                    let mut unit = Unit::default();
                    self.join(given, file, &mut unit);
                    self.units.push(unit);
                    at += 2;
                }
                (Rust::Word(word), Some(Rust::Mark('!')), Some(Rust::Group(given)))
                    if self.arms(word, file).is_some() =>
                {
                    let (home, full) = self.expanded(word, given, file).unwrap();
                    self.walk(&full, &home);
                    at += 2;
                }
                (Rust::Word(word), next, _) => {
                    let built_in_sight = word != "AssertSqlSafe"
                        || matches!(next, Some(Rust::Group(inside)) if matches!(
                            inside.as_slice(),
                            [Rust::Word(format), Rust::Mark('!'), Rust::Group(given)]
                                if format == "format" && puts_in_constants_only(given)
                        ));
                    if !built_in_sight || READS_SQL_FROM_ELSEWHERE.contains(&word.as_str()) {
                        self.unread.push(word.clone());
                    }
                }
                (Rust::Text { value, at }, _, _) => {
                    let mut unit = Unit::default();
                    unit.add(value, at);
                    self.units.push(unit);
                }
                (Rust::Group(inside), _, _) => self.walk(inside, file),
                (Rust::Mark(_), _, _) => {}
            }
        }
    }

    fn join(&mut self, tree: &[Rust], file: &str, unit: &mut Unit) {
        for part in parted(tree) {
            match part {
                [Rust::Text { value, at }] => unit.add(value, at),
                [Rust::Group(inside)] => self.join(inside, file, unit),
                [Rust::Word(word), Rust::Mark('!'), Rust::Group(given)] if word == "concat" => {
                    self.join(given, file, unit);
                }
                [Rust::Word(word), Rust::Mark('!'), Rust::Group(given)]
                    if self.arms(word, file).is_some() =>
                {
                    let (home, full) = self.expanded(word, given, file).unwrap();
                    self.join(&full, &home, unit);
                }
                _ => {
                    unit.text.push(UNKNOWN);
                    self.unread.push("concat".to_owned());
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Sql {
    Word(String),
    Text(String),
    Mark(char),
    Unknown,
}

struct Tokens<'t> {
    text: &'t str,
    tokens: Vec<(Sql, Range<usize>)>,
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sql(text: &str) -> Tokens<'_> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(character) = text[at..].chars().next() {
        let rest = &text[at..];
        let after = at + character.len_utf8();
        let quoted = |quote: char| {
            let mut to = after;
            loop {
                to += text[to..].find(quote)? + 1;
                if text[to..].starts_with(quote) {
                    to += 1;
                } else {
                    return Some(to);
                }
            }
        };
        let (token, to) = if character.is_whitespace() {
            (None, after)
        } else if rest.starts_with("--") {
            (None, at + rest.find(['\n', '\r']).unwrap_or(rest.len()))
        } else if rest.starts_with("/*") {
            (None, at + rest.find("*/").map_or(rest.len(), |end| end + 2))
        } else if let Some(to) = Some(character).filter(|one| *one == '\'').and_then(&quoted) {
            (Some(Sql::Text(text[after..to - 1].to_owned())), to)
        } else if let Some(to) = Some(character).filter(|one| *one == '"').and_then(&quoted) {
            (Some(Sql::Word(text[after..to - 1].to_owned())), to)
        } else if character == UNKNOWN {
            (Some(Sql::Unknown), after)
        } else if character == '{' {
            (
                Some(Sql::Unknown),
                at + rest.find('}').map_or(rest.len(), |end| end + 1),
            )
        } else if character.is_alphanumeric() || character == '_' {
            let to = at
                + rest
                    .find(|one: char| !(one.is_alphanumeric() || one == '_'))
                    .unwrap_or(rest.len());
            (Some(Sql::Word(text[at..to].to_lowercase())), to)
        } else {
            (Some(Sql::Mark(character)), after)
        };
        tokens.extend(token.map(|token| (token, at..to)));
        at = to;
    }
    Tokens { text, tokens }
}

struct Statement {
    table: String,
    columns: Vec<Column>,
    statement: String,
    at: usize,
}

impl Tokens<'_> {
    fn word(&self, at: usize) -> Option<&str> {
        match self.tokens.get(at) {
            Some((Sql::Word(word), _)) => Some(word),
            _ => None,
        }
    }

    fn is(&self, at: usize, words: &[&str]) -> bool {
        words
            .iter()
            .enumerate()
            .all(|(more, word)| self.word(at + more) == Some(word))
    }

    fn mark(&self, at: usize, mark: char) -> bool {
        matches!(self.tokens.get(at), Some((Sql::Mark(one), _)) if *one == mark)
    }

    fn open_ended(&self, at: usize) -> bool {
        matches!(self.tokens.get(at), None | Some((Sql::Unknown, _)))
    }

    fn name(&self, at: usize) -> Result<(String, usize), String> {
        let mut at = at + usize::from(self.word(at) == Some("only"));
        let mut name = self.word(at).ok_or("no table is named")?.to_owned();
        while self.mark(at + 1, '.') {
            at += 2;
            let inside = self.word(at).ok_or("no table is named")?;
            name = if name == "public" {
                inside.to_owned()
            } else {
                format!("{name}.{inside}")
            };
        }
        if self.tokens.get(at + 1).is_some_and(|(token, range)| {
            *token == Sql::Unknown && range.start == self.tokens[at].1.end
        }) {
            return Err("the name of the table goes on".to_owned());
        }
        at += 1;
        Ok((name, at + usize::from(self.mark(at, '*'))))
    }

    fn end(&self, from: usize, ends: impl Fn(usize) -> bool) -> usize {
        let mut depth = 0;
        for at in from..self.tokens.len() {
            match self.tokens[at].0 {
                Sql::Mark(')' | ']') if depth == 0 => return at,
                Sql::Mark('(' | '[') => depth += 1,
                Sql::Mark(')' | ']') => depth -= 1,
                _ if depth == 0 && (self.mark(at, ';') || ends(at)) => return at,
                _ => {}
            }
        }
        self.tokens.len()
    }

    fn between(&self, from: usize, to: usize) -> String {
        if from >= to {
            return String::new();
        }
        flat(&self.text[self.tokens[from].1.start..self.tokens[to - 1].1.end])
    }

    fn items(&self, from: usize, to: usize) -> Vec<Range<usize>> {
        let mut items = Vec::new();
        let mut from = from;
        loop {
            let comma = self.end(from, |at| self.mark(at, ',')).min(to);
            items.push(from..comma);
            if comma == to {
                return items;
            }
            from = comma + 1;
        }
    }

    fn names(&self, from: usize) -> Result<(Vec<String>, usize), String> {
        let to = self.end(from + 1, |_| false);
        if !self.mark(from, '(') || !self.mark(to, ')') {
            return Err("its columns are not listed".to_owned());
        }
        self.items(from + 1, to)
            .into_iter()
            .map(|item| {
                self.word(item.start)
                    .filter(|_| item.len() == 1)
                    .map(str::to_owned)
                    .ok_or_else(|| "a column is not named".to_owned())
            })
            .collect::<Result<_, _>>()
            .map(|names| (names, to + 1))
    }

    fn assigned(&self, from: usize) -> Result<(Vec<Column>, usize), String> {
        let to = self.end(from, |at| {
            self.is(at, &["where"])
                || self.is(at, &["returning"])
                || (self.is(at, &["from"]) && !self.is(at - 1, &["distinct"]))
        });
        if self.tokens[from..to]
            .iter()
            .any(|(token, _)| *token == Sql::Unknown)
        {
            return Err("what it sets is not spelled out".to_owned());
        }
        let mut columns = Vec::new();
        for item in self.items(from, to) {
            let (names, equals) = if self.mark(item.start, '(') {
                self.names(item.start)?
            } else {
                let name = self.word(item.start).filter(|_| !item.is_empty());
                (
                    vec![name.ok_or("a column is not named")?.to_owned()],
                    item.start + 1,
                )
            };
            if !self.mark(equals, '=') || equals + 1 >= item.end {
                return Err("a column is set to nothing".to_owned());
            }
            let value = self.between(equals + 1, item.end);
            columns.extend(names.into_iter().map(|name| Column {
                name,
                value: value.clone(),
            }));
        }
        Ok((columns, to))
    }

    fn set_of(&self, from: usize) -> Result<usize, String> {
        let named = from + usize::from(self.word(from) == Some("as"));
        [from, named + 1]
            .into_iter()
            .find(|at| self.is(*at, &["set"]))
            .map(|at| at + 1)
            .ok_or_else(|| "no SET follows the table".to_owned())
    }
}

fn row(value: &str) -> Column {
    Column {
        name: A_ROW.to_owned(),
        value: value.to_owned(),
    }
}

fn statements(text: &str) -> Result<Vec<Statement>, String> {
    let read = sql(text);
    let mut found = Vec::new();
    let mut of_a_conflict = Vec::new();
    for at in 0..read.tokens.len() {
        let Some(word) = read.word(at) else {
            continue;
        };
        let before = at.checked_sub(1).and_then(|before| read.word(before));
        let to = read.end(at, |at| read.is(at, &["returning"]));
        let mut keep = |table: String, columns: Vec<Column>| {
            found.push(Statement {
                table,
                columns,
                statement: read.between(at, to),
                at: read.tokens[at].1.start,
            });
        };
        match word {
            "insert" if read.is(at + 1, &["into"]) => {
                let (table, mut next) = read.name(at + 2)?;
                if read.is(next, &["as"]) {
                    next += 2;
                }
                let (names, next) = read.names(next)?;
                let whole = read.between(at, to);
                let mut columns: Vec<Column> = names
                    .into_iter()
                    .map(|name| Column {
                        name,
                        value: whole.clone(),
                    })
                    .collect();
                columns.push(row("added"));
                let conflict = read.end(next, |at| read.is(at, &["do", "update"]));
                if conflict < to {
                    of_a_conflict.push(conflict + 1);
                    if !read.is(conflict + 2, &["set"]) {
                        return Err("no SET follows DO UPDATE".to_owned());
                    }
                    columns.extend(read.assigned(conflict + 3)?.0);
                }
                keep(table, columns);
            }
            "merge" if read.is(at + 1, &["into"]) || read.open_ended(at + 1) => {
                return Err("a MERGE is not read, so write it as other statements".to_owned());
            }
            "insert" | "update" | "delete" if before == Some("then") => {
                return Err("it is an action of a MERGE".to_owned());
            }
            "update" if matches!(before, Some("for" | "key")) => {}
            "update" if before == Some("do") => {
                if !of_a_conflict.contains(&at) {
                    return Err("DO UPDATE follows no INSERT".to_owned());
                }
            }
            "update" => {
                let (table, next) = read.name(at + 1)?;
                let (columns, _) = read.assigned(read.set_of(next)?)?;
                keep(table, columns);
            }
            "delete" if read.is(at + 1, &["from"]) => {
                keep(read.name(at + 2)?.0, vec![row("removed")]);
            }
            "truncate" => {
                let mut next = at + 1 + usize::from(read.is(at + 1, &["table"]));
                loop {
                    let (table, after) = read.name(next)?;
                    keep(table, vec![row("removed")]);
                    if !read.mark(after, ',') {
                        next = after;
                        break;
                    }
                    next = after + 1;
                }
                let whole = read.end(next, |_| false);
                if (next..whole).any(|at| read.is(at, &["cascade"])) {
                    return Err("it also empties the tables that refer to it".to_owned());
                }
            }
            "insert" | "delete" if read.open_ended(at + 1) => {
                return Err("the statement is cut off".to_owned());
            }
            "copy" if matches!(read.tokens.get(at + 1), Some((Sql::Unknown, _))) => {
                return Err("no table is named".to_owned());
            }
            "copy" => {
                if let Ok((table, next)) = read.name(at + 1) {
                    let next = read.names(next).map_or(next, |(_, next)| next);
                    if read.is(next, &["from"]) || read.mark(next, '(') {
                        return Err(format!(
                            "a COPY into {table} is not read, so write it as an INSERT"
                        ));
                    }
                }
            }
            "create" | "alter" | "drop" if (1..=3).any(|more| read.is(at + more, &["table"])) => {
                return Err("it changes a table itself".to_owned());
            }
            _ => {}
        }
    }
    Ok(found)
}

pub fn tables_left_by(migrations: &[(String, String)]) -> Result<Tables, String> {
    let mut tables = Tables::new();
    for (file, text) in migrations {
        let read = sql(text);
        for at in 0..read.tokens.len() {
            change(&read, at, &mut tables).map_err(|why| {
                format!(
                    "{file}: {why}: {}",
                    read.between(at, read.end(at, |_| false))
                )
            })?;
        }
    }
    Ok(tables)
}

fn change(read: &Tokens<'_>, at: usize, tables: &mut Tables) -> Result<(), String> {
    let skip =
        |from: usize, words: &[&str]| from + if read.is(from, words) { words.len() } else { 0 };
    if let Some((Sql::Text(text), _)) = read.tokens.get(at) {
        let inside = sql(text);
        return if (0..inside.tokens.len()).any(|at| {
            matches!(inside.word(at), Some("create" | "alter" | "drop"))
                && inside.is(at + 1, &["table"])
        }) {
            Err("a table is changed inside a text".to_owned())
        } else {
            Ok(())
        };
    }
    let unlogged = skip(at + 1, &["unlogged"]);
    if read.is(at, &["create"]) && read.is(unlogged, &["table"]) {
        let (table, next) = read.name(skip(unlogged + 1, &["if", "not", "exists"]))?;
        let to = read.end(next + 1, |_| false);
        if !read.mark(next, '(') || !read.mark(to, ')') {
            return Err("its columns are not listed".to_owned());
        }
        let columns = read
            .items(next + 1, to)
            .into_iter()
            .filter_map(|item| read.word(item.start))
            .filter(|word| {
                ![
                    "primary",
                    "unique",
                    "constraint",
                    "check",
                    "foreign",
                    "exclude",
                ]
                .contains(word)
            })
            .map(str::to_owned)
            .collect();
        tables.entry(table).or_insert(columns);
    } else if read.is(at, &["drop", "table"]) {
        let from = skip(at + 2, &["if", "exists"]);
        for item in read.items(from, read.end(from, |_| false)) {
            tables.remove(&read.name(item.start)?.0);
        }
    } else if read.is(at, &["alter", "table"]) {
        let (table, from) = read.name(skip(at + 2, &["if", "exists"]))?;
        for item in read.items(from, read.end(from, |_| false)) {
            let mut columns = tables
                .remove(&table)
                .ok_or_else(|| format!("{table} is not there"))?;
            let mut named = table.clone();
            let column = skip(item.start + 1, &["column"]);
            let existing = skip(column, &["if", "exists"]);
            let gone = |columns: &mut Vec<String>, name: &str| {
                columns.retain(|column| column != name);
            };
            match read.word(item.start) {
                Some("add" | "drop")
                    if matches!(
                        read.word(item.start + 1),
                        Some("constraint" | "check" | "unique" | "primary" | "foreign" | "exclude")
                    ) => {}
                Some("alter" | "validate" | "set" | "enable" | "disable") => {}
                Some("add") => {
                    let name = read.word(skip(column, &["if", "not", "exists"]));
                    columns.push(name.ok_or("a column is not named")?.to_owned());
                }
                Some("drop") => gone(
                    &mut columns,
                    read.word(existing).ok_or("a column is not named")?,
                ),
                Some("rename") if read.is(item.start + 1, &["to"]) => {
                    named = read.name(item.start + 2)?.0;
                }
                Some("rename") if read.is(item.start + 1, &["constraint"]) => {}
                Some("rename") => {
                    gone(
                        &mut columns,
                        read.word(column).ok_or("a column is not named")?,
                    );
                    let name = read
                        .word(column + 2)
                        .filter(|_| read.is(column + 1, &["to"]));
                    columns.push(name.ok_or("a column is not named")?.to_owned());
                }
                _ => return Err("this change of a table is not known".to_owned()),
            }
            tables.insert(named, columns);
        }
    }
    Ok(())
}
