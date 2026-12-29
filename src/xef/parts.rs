//! Splits an exchange file into named parts and tells, for each one, what is
//! logic, what is comment and what is only drawing.
//!
//! It reads the XML itself, not the model: whatever is not recognised as
//! drawing or comment stays in the logic, so a change is never lost because
//! the model does not know it. Dates, checksums and the identifiers that
//! Control Expert generates again on every export are left out.

use super::st_lint::extract_st_uses;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PartKind {
    Section,
    Dfb,
    Ddt,
    Variable,
    Task,
    Configuration,
    Settings,
    Screen,
    AnimationTable,
    Module,
    Library,
}

impl PartKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Section => "section",
            Self::Dfb => "dfb",
            Self::Ddt => "ddt",
            Self::Variable => "variable",
            Self::Task => "task",
            Self::Configuration => "configuration",
            Self::Settings => "settings",
            Self::Screen => "screen",
            Self::AnimationTable => "animation_table",
            Self::Module => "functional_module",
            Self::Library => "library_block",
        }
    }

    /// Kinds that decide what the PLC program does.
    pub fn is_program(self) -> bool {
        matches!(
            self,
            Self::Section | Self::Dfb | Self::Ddt | Self::Variable | Self::Task
        )
    }
}

/// Fingerprints of one named part of the file.
#[derive(Debug, Clone)]
pub struct Part {
    pub kind: PartKind,
    pub name: String,
    pub logic: u64,
    /// Order in which unconnected FBD networks that share a variable run.
    pub order: u64,
    pub comments: u64,
    pub drawing: u64,
    /// The logic in readable form, to tell what changed.
    pub lines: Vec<String>,
    /// The readable form of `order`.
    pub order_lines: Vec<String>,
}

fn hash<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn hash_sorted(mut lines: Vec<String>) -> u64 {
    lines.sort_unstable();
    hash(&lines)
}

/// Contents of a part while it is being read.
#[derive(Default)]
struct Body {
    /// Everything that decides the behaviour, already in a comparable order.
    logic: Vec<String>,
    lines: Vec<String>,
    order: Vec<String>,
    comments: Vec<String>,
    drawing: Vec<String>,
}

impl Body {
    /// For contents whose readable lines are the logic, in this order.
    fn line(&mut self, line: String) {
        self.logic.push(line.clone());
        self.lines.push(line);
    }

    fn append(&mut self, prefix: &str, other: Body) {
        let add = |to: &mut Vec<String>, from: Vec<String>| {
            to.extend(from.into_iter().map(|l| format!("{prefix}{l}")));
        };
        add(&mut self.logic, other.logic);
        add(&mut self.lines, other.lines);
        add(&mut self.order, other.order);
        add(&mut self.comments, other.comments);
        add(&mut self.drawing, other.drawing);
    }

    fn into_part(mut self, kind: PartKind, name: &str) -> Part {
        self.order.sort_unstable();
        Part {
            kind,
            name: name.to_owned(),
            logic: hash(&self.logic),
            order: hash(&self.order),
            comments: hash_sorted(self.comments),
            drawing: hash_sorted(self.drawing),
            lines: self.lines,
            order_lines: self.order,
        }
    }
}

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(|c| c.is_element())
}

fn tag<'a>(node: Node<'a, '_>) -> &'a str {
    node.tag_name().name()
}

fn text(node: Node) -> String {
    node.children()
        .filter_map(|c| c.text().filter(|_| c.is_text()))
        .collect()
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> &'a str {
    node.attribute(name).unwrap_or_default()
}

/// Attributes that Control Expert writes again on every export.
fn is_volatile(name: &str) -> bool {
    matches!(
        name,
        "dateTime"
            | "creationDate"
            | "modificationDate"
            | "FMId"
            | "FMOrder"
            | "SectionOrder"
            | "stepID"
    )
}

/// `<attribute name="...">` entries that describe the type for the editor.
fn is_editor_attribute(name: &str) -> bool {
    matches!(
        name,
        "TypeCodeCheckSumString"
            | "TypeSignatureCheckSumString"
            | "TypeDescriptiveForm"
            | "PositionPin"
    )
}

#[derive(Clone, Copy)]
enum Positions {
    Skip,
    /// Relative to this origin.
    From(i64, i64),
}

fn position(node: Node) -> (i64, i64) {
    let read = |name| attr(node, name).parse().unwrap_or_default();
    (read("posX"), read("posY"))
}

fn own_position(node: Node) -> (i64, i64) {
    elements(node)
        .find(|c| tag(*c) == "objPosition")
        .map(position)
        .unwrap_or_default()
}

/// Compact text of a whole element, without comments, volatile or empty attributes.
fn canon(node: Node, positions: Positions) -> String {
    let name = tag(node);
    let mut out = String::from(name);
    if matches!(name, "objPosition") {
        if let Positions::From(x, y) = positions {
            let p = position(node);
            out.push_str(&format!("@{},{}", p.0 - x, p.1 - y));
        }
        return out;
    }
    let mut attrs: Vec<(&str, &str)> = node
        .attributes()
        .filter(|a| !is_volatile(a.name()) && !a.value().trim().is_empty())
        .map(|a| (a.name(), a.value()))
        .collect();
    attrs.sort_unstable();
    for (k, v) in attrs {
        out.push_str(&format!(" {k}={v}"));
    }
    let own = text(node);
    if !own.trim().is_empty() {
        out.push_str(&format!(" \"{}\"", own.trim()));
    }
    let inner: Vec<String> = elements(node)
        .filter(|c| {
            !matches!(tag(*c), "comment" | "textBox" | "gridObjPosition")
                && !(tag(*c) == "objPosition" && matches!(positions, Positions::Skip))
        })
        .map(|c| canon(c, positions))
        .collect();
    if !inner.is_empty() {
        out.push_str(&format!(" [{}]", inner.join("; ")));
    }
    out
}

fn collect_comments(node: Node, body: &mut Body) {
    for n in node.descendants().filter(|n| n.is_element()) {
        if matches!(tag(n), "comment" | "textBox") {
            let t = text(n);
            if !t.trim().is_empty() {
                body.comments.push(t.trim().to_owned());
            }
        }
    }
}

/// Position and size of every element that has them.
fn collect_drawing(node: Node, body: &mut Body) {
    for n in node.descendants().filter(|n| n.is_element()) {
        let mut line = String::new();
        for a in n.attributes() {
            if matches!(
                a.name(),
                "width" | "height" | "nbRows" | "nbColumns" | "connectorText" | "connectorVisible"
            ) {
                line.push_str(&format!(" {}={}", a.name(), a.value()));
            }
        }
        for p in elements(n) {
            if matches!(tag(p), "objPosition" | "gridObjPosition") {
                let (x, y) = position(p);
                line.push_str(&format!(" @{x},{y}"));
            }
        }
        if !line.is_empty() {
            body.drawing.push(format!(
                "{} {}{}{line}",
                tag(n),
                attr(n, "instanceName"),
                attr(n, "parentObjectName")
            ));
        }
    }
}

/// Characters that together are one operator or the start or end of a comment.
fn would_join(a: char, b: char) -> bool {
    matches!(
        (a, b),
        (':' | '<' | '>', '=')
            | ('<' | '=', '>')
            | ('*', '*' | ')')
            | ('(', '*')
            | ('/', '/')
            | ('.', '.')
    )
}

/// Reads code character by character: `code` gets everything outside comments, in upper case
/// outside string literals and with single spaces, and `comments` the comments.
fn split_code(source: &str, keep_lines: bool) -> (String, Vec<String>) {
    let mut code = String::with_capacity(source.len());
    let mut comments = Vec::new();
    let chars: Vec<char> = source.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut gap = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '(' && next == Some('*') {
            let start = i + 2;
            let mut depth = 1;
            i = start;
            while i < chars.len() && depth > 0 {
                match (chars[i], chars.get(i + 1)) {
                    ('(', Some('*')) => {
                        depth += 1;
                        i += 1;
                    }
                    ('*', Some(')')) => {
                        depth -= 1;
                        i += 1;
                    }
                    ('\n', _) if keep_lines => code.push('\n'),
                    _ => {}
                }
                i += 1;
            }
            let end = i.saturating_sub(2).max(start);
            let comment: String = chars[start..end].iter().collect();
            comments.push(comment.split_whitespace().collect::<Vec<_>>().join(" "));
            gap = true;
        } else if c == '/' && next == Some('/') {
            let start = i + 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            let comment: String = chars[start.min(i)..i].iter().collect();
            comments.push(comment.trim().to_owned());
            gap = true;
        } else if c == '\'' || c == '"' {
            code.push(c);
            i += 1;
            while i < chars.len() {
                code.push(chars[i]);
                if chars[i] == '$' && i + 1 < chars.len() {
                    i += 1;
                    code.push(chars[i]);
                } else if chars[i] == c {
                    i += 1;
                    break;
                }
                i += 1;
            }
            gap = false;
        } else if c.is_whitespace() {
            if c == '\n' && keep_lines {
                code.push('\n');
            }
            gap = true;
            i += 1;
        } else {
            // A space only matters where removing it would join two words or two operators.
            if gap
                && let Some(last) = code.chars().last()
                && last != '\n'
                && ((word(last) && word(c)) || would_join(last, c))
            {
                code.push(' ');
            }
            gap = false;
            code.extend(c.to_uppercase());
            i += 1;
        }
    }
    (code, comments)
}

fn read_code(node: Node, body: &mut Body) {
    let source = text(node);
    let by_line = tag(node) == "ILSource";
    let (whole, comments) = split_code(&source, by_line);
    let (lines, _) = split_code(&source, true);
    let clean = |s: &str| -> Vec<String> {
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect()
    };
    if by_line {
        body.logic.extend(clean(&whole));
    } else {
        body.logic.push(whole);
    }
    body.lines.extend(clean(&lines));
    body.comments
        .extend(comments.into_iter().filter(|c| !c.is_empty()));
}

struct Block<'a> {
    instance: &'a str,
    kind: &'a str,
    /// Type, instance, pins and variables, without wires.
    content: String,
    after: &'a str,
    at: (i64, i64),
    reads: HashSet<String>,
    writes: HashSet<String>,
}

fn read_block<'a>(node: Node<'a, '_>) -> Block<'a> {
    let instance = attr(node, "instanceName");
    let mut content = attr(node, "typeName").to_owned();
    // `.12` is a number given by the editor; a real instance is a variable.
    if !instance.starts_with('.') && !instance.is_empty() {
        content.push_str(&format!(" {instance}"));
    }
    let extra = attr(node, "additionnalPinNumber");
    if !matches!(extra, "" | "0") {
        content.push_str(&format!(" +{extra} pins"));
    }
    if attr(node, "enEnO") == "true" {
        content.push_str(" EN/ENO");
    }
    let mut block = Block {
        instance,
        kind: attr(node, "typeName"),
        content: String::new(),
        after: "",
        at: (0, 0),
        reads: HashSet::new(),
        writes: HashSet::new(),
    };
    let (x, y) = own_position(node);
    block.at = (y, x);
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for d in elements(node) {
        if tag(d) != "descriptionFFB" {
            if !matches!(tag(d), "objPosition" | "comment") {
                content.push_str(&format!(" {{{}}}", canon(d, Positions::From(0, 0))));
            }
            continue;
        }
        block.after = attr(d, "execAfter");
        for p in elements(d) {
            let effective = attr(p, "effectiveParameter").trim();
            let not = if attr(p, "invertedPin") == "true" {
                "NOT "
            } else {
                ""
            };
            // Control Expert writes every pin; a pin without variable adds nothing.
            if effective.is_empty() && not.is_empty() {
                continue;
            }
            let pin = format!("{}={not}{effective}", attr(p, "formalParameter"));
            let is_output = tag(p) == "outputVariable";
            for (i, u) in extract_st_uses(effective).into_iter().enumerate() {
                let root = u.root.to_ascii_uppercase();
                if is_output && i == 0 {
                    block.writes.insert(root);
                } else {
                    block.reads.insert(root);
                }
            }
            if is_output {
                outputs.push(pin);
            } else {
                inputs.push(pin);
            }
        }
    }
    inputs.sort_unstable();
    outputs.sort_unstable();
    if !inputs.is_empty() {
        content.push_str(&format!(" in({})", inputs.join(", ")));
    }
    if !outputs.is_empty() {
        content.push_str(&format!(" out({})", outputs.join(", ")));
    }
    block.content = content;
    block
}

struct Wire {
    from: usize,
    from_pin: String,
    to: usize,
    to_pin: String,
}

fn read_network(network: Node, body: &mut Body) {
    let mut blocks = Vec::new();
    let mut others = Vec::new();
    let mut links = Vec::new();
    for n in elements(network) {
        match tag(n) {
            "FFBBlock" => blocks.push(read_block(n)),
            "linkFB" => links.push(n),
            "textBox" => {}
            // Jumps, labels and anything new: their place may matter.
            _ => others.push(canon(n, Positions::From(0, 0))),
        }
    }
    let index: HashMap<&str, usize> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.instance, i))
        .collect();
    let mut wires = Vec::new();
    for l in links {
        let end = |name| elements(l).find(|c| tag(*c) == name);
        let (Some(a), Some(b)) = (end("linkSource"), end("linkDestination")) else {
            others.push(canon(l, Positions::From(0, 0)));
            continue;
        };
        let (Some(&from), Some(&to)) = (
            index.get(attr(a, "parentObjectName")),
            index.get(attr(b, "parentObjectName")),
        ) else {
            others.push(canon(l, Positions::From(0, 0)));
            continue;
        };
        wires.push(Wire {
            from,
            from_pin: attr(a, "pinName").to_owned(),
            to,
            to_pin: attr(b, "pinName").to_owned(),
        });
    }

    // Each block is described by its content and, round after round, by its neighbours, so the
    // result does not depend on the numbers the editor gives to the blocks.
    let first: Vec<u64> = blocks.iter().map(|b| hash(&b.content)).collect();
    let mut prints = first.clone();
    let mut classes = 0;
    for _ in 0..blocks.len().min(64) {
        let mut around: Vec<Vec<(u8, &str, &str, u64)>> = vec![Vec::new(); blocks.len()];
        for w in &wires {
            around[w.to].push((0, &w.to_pin, &w.from_pin, prints[w.from]));
            around[w.from].push((1, &w.from_pin, &w.to_pin, prints[w.to]));
        }
        let next: Vec<u64> = around
            .iter_mut()
            .enumerate()
            .map(|(i, a)| {
                a.sort_unstable();
                let after = index
                    .get(blocks[i].after)
                    .map_or_else(|| hash(blocks[i].after), |j| prints[*j]);
                hash(&(first[i], &*a, after))
            })
            .collect();
        prints = next;
        let now = prints.iter().collect::<HashSet<_>>().len();
        if now == classes {
            break;
        }
        classes = now;
    }
    let mut graph: Vec<String> = prints.iter().map(|p| format!("{p:016x}")).collect();
    graph.sort_unstable();
    others.sort_unstable();
    body.logic.push(format!("network {}", graph.join(" ")));
    body.logic.extend(others.iter().cloned());
    body.lines.extend(others);

    for (i, b) in blocks.iter().enumerate() {
        let mut sources: Vec<String> = wires
            .iter()
            .filter(|w| w.to == i)
            .map(|w| {
                let s = &blocks[w.from];
                let who = if s.instance.starts_with('.') {
                    s.content.as_str()
                } else {
                    s.instance
                };
                format!("{} wired to {}.{}", w.to_pin, who, w.from_pin)
            })
            .collect();
        sources.sort_unstable();
        let mut line = b.content.clone();
        for s in sources {
            line.push_str(&format!("; {s}"));
        }
        if !b.after.is_empty() {
            let who = index.get(b.after).map_or(b.after, |j| blocks[*j].kind);
            line.push_str(&format!("; forced to run after {who}"));
        }
        body.lines.push(line);
    }
    read_order(&blocks, &wires, body);
}

/// Networks without a wire between them run from top to bottom, so moving one can change which
/// runs first. That only matters when one writes a variable that the other uses.
fn read_order(blocks: &[Block], wires: &[Wire], body: &mut Body) {
    let mut network: Vec<usize> = (0..blocks.len()).collect();
    fn root(network: &mut [usize], mut i: usize) -> usize {
        while network[i] != i {
            network[i] = network[network[i]];
            i = network[i];
        }
        i
    }
    for w in wires {
        let (a, b) = (root(&mut network, w.from), root(&mut network, w.to));
        network[a] = b;
    }
    let mut top: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
    for (i, b) in blocks.iter().enumerate() {
        let r = root(&mut network, i);
        let t = top.entry(r).or_insert(b.at);
        *t = (*t).min(b.at);
    }
    let reaches = |from: usize, to: usize| {
        let mut seen = HashSet::from([from]);
        let mut pending = vec![from];
        while let Some(i) = pending.pop() {
            if i == to {
                return true;
            }
            for w in wires.iter().filter(|w| w.from == i) {
                if seen.insert(w.to) {
                    pending.push(w.to);
                }
            }
        }
        false
    };
    for i in 0..blocks.len() {
        for j in (i + 1)..blocks.len() {
            let (a, b) = (&blocks[i], &blocks[j]);
            let mut shared: Vec<&String> = a
                .writes
                .iter()
                .filter(|v| b.writes.contains(*v) || b.reads.contains(*v))
                .chain(b.writes.iter().filter(|v| a.reads.contains(*v)))
                .collect();
            if shared.is_empty() {
                continue;
            }
            shared.sort_unstable();
            shared.dedup();
            let (ra, rb) = (root(&mut network, i), root(&mut network, j));
            let (pa, pb) = if ra == rb {
                if reaches(i, j) || reaches(j, i) {
                    continue; // The wire decides, wherever they are.
                }
                (a.at, b.at)
            } else {
                (top[&ra], top[&rb])
            };
            let (x, y) = if pa <= pb { (a, b) } else { (b, a) };
            for v in shared {
                body.order
                    .push(format!("{v}: [{}] runs before [{}]", x.content, y.content));
            }
        }
    }
}

fn read_ladder(source: Node, body: &mut Body) {
    for network in elements(source) {
        let has_blocks = network
            .descendants()
            .any(|n| matches!(tag(n), "FFBBlock" | "linkFB"));
        let mut wires = Vec::new();
        for line in elements(network) {
            if tag(line) == "textBox" {
                continue;
            }
            // Control Expert writes the wires in any order.
            if tag(line) == "linkFB" {
                wires.push(canon(line, Positions::From(0, 0)));
                continue;
            }
            // Blocks are joined to the contacts by their place in the grid: there, drawing and
            // logic cannot be told apart and everything counts.
            let empty = elements(line).all(|c| tag(c) == "emptyLine");
            if has_blocks || !empty {
                body.line(canon(line, Positions::From(0, 0)));
            }
        }
        wires.sort_unstable();
        for w in wires {
            body.line(w);
        }
    }
}

fn read_chart(source: Node, body: &mut Body) {
    let objects: Vec<Node> = source
        .descendants()
        .filter(|n| n.parent().is_some_and(|p| tag(p) == "networkSFC") && n.is_element())
        .filter(|n| tag(*n) != "textBox")
        .collect();
    // Steps and transitions are joined by their place in the grid. Moving the whole chart keeps it.
    let placed = || {
        objects
            .iter()
            .filter(|n| elements(**n).any(|c| tag(c) == "objPosition"))
            .map(|n| own_position(*n))
    };
    let x = placed().map(|p| p.0).min().unwrap_or_default();
    let y = placed().map(|p| p.1).min().unwrap_or_default();
    let mut lines: Vec<String> = objects
        .iter()
        .map(|n| canon(*n, Positions::From(x, y)))
        .collect();
    lines.sort_unstable();
    for l in lines {
        body.line(l);
    }
}

fn read_source(node: Node, body: &mut Body) {
    match tag(node) {
        "STSource" | "ILSource" => {
            read_code(node, body);
            return;
        }
        "FBDSource" => {
            for network in elements(node) {
                read_network(network, body);
            }
        }
        "LDSource" => read_ladder(node, body),
        "chartSource" | "macroSource" => read_chart(node, body),
        "actionSource" | "transitionSource" => {
            let mut inner = Body::default();
            for c in elements(node) {
                read_source(c, &mut inner);
            }
            let name = format!(
                "{} {}: ",
                tag(node).trim_end_matches("Source"),
                attr(node, "name")
            );
            body.append(&name, inner);
            return;
        }
        "comment" => {}
        _ => body.line(canon(node, Positions::From(0, 0))),
    }
    collect_comments(node, body);
    collect_drawing(node, body);
}

fn read_program(node: Node) -> Option<Part> {
    let ident = elements(node).find(|c| tag(*c) == "identProgram")?;
    let mut body = Body::default();
    body.line(canon(ident, Positions::Skip).replace("identProgram ", ""));
    // The name is the key and the task has its own part.
    collect_comments(ident, &mut body);
    for c in elements(node).filter(|c| tag(*c) != "identProgram") {
        read_source(c, &mut body);
    }
    Some(body.into_part(PartKind::Section, attr(ident, "name")))
}

/// Type, value and attributes of a variable, field or pin, one per line.
fn read_variable(node: Node, body: &mut Body) {
    let address = attr(node, "topologicalAddress");
    body.line(format!("type: {}", attr(node, "typeName")));
    if !address.is_empty() {
        body.line(format!("address: {address}"));
    }
    let mut rest = Vec::new();
    for c in elements(node) {
        match tag(c) {
            "comment" => {}
            "variableInit" => rest.push(format!("value: {}", attr(c, "value"))),
            "attribute" if is_editor_attribute(attr(c, "name")) => {
                body.drawing.push(canon(c, Positions::Skip));
            }
            // The default, which some versions write and others leave out.
            "attribute" if attr(c, "name") == "TimeStampSource" && attr(c, "value") == "0" => {}
            "attribute" => rest.push(format!(
                "attribute {}: {}",
                attr(c, "name"),
                attr(c, "value")
            )),
            "instanceElementDesc" => element_values(c, "", &mut rest),
            _ => rest.push(canon(c, Positions::Skip)),
        }
    }
    rest.sort_unstable();
    for r in rest {
        body.line(r);
    }
    collect_comments(node, body);
}

fn element_values(node: Node, prefix: &str, out: &mut Vec<String>) {
    let name = attr(node, "name");
    let dot = if prefix.is_empty() || name.starts_with('[') {
        ""
    } else {
        "."
    };
    let path = format!("{prefix}{dot}{name}");
    for c in elements(node) {
        match tag(c) {
            "instanceElementDesc" => element_values(c, &path, out),
            "comment" => {}
            "attribute" => out.push(format!(
                "element {path} {}: {}",
                attr(c, "name"),
                attr(c, "value")
            )),
            _ => out.push(format!("element {path}: {}", canon(c, Positions::Skip))),
        }
    }
}

/// Fields, pins and code of a DDT or DFB.
fn read_type(node: Node, kind: PartKind, name: &str) -> Part {
    let mut body = Body::default();
    let mut attributes = Vec::new();
    for c in elements(node) {
        match tag(c) {
            "comment" => {}
            "attribute" if is_editor_attribute(attr(c, "name")) => {}
            "attribute" => attributes.push(format!(
                "attribute {}: {}",
                attr(c, "name"),
                attr(c, "value")
            )),
            // Copy of the pins for other tools.
            "ExternalToolsOnly" if kind == PartKind::Dfb => {}
            "FBProgram" => {
                let mut inner = Body::default();
                for s in elements(c) {
                    read_source(s, &mut inner);
                }
                body.append(&format!("section {}: ", attr(c, "name")), inner);
            }
            list if elements(c).any(|v| tag(v) == "variables") => {
                let mut pins: Vec<Node> = elements(c).filter(|v| tag(*v) == "variables").collect();
                if kind == PartKind::Dfb {
                    pins.sort_by_key(|v| attr(*v, "name").to_owned());
                }
                for v in pins {
                    let mut inner = Body::default();
                    read_variable(v, &mut inner);
                    let all = inner.lines.join(", ");
                    let line = format!("{list} {}: {all}", attr(v, "name"));
                    body.comments.append(&mut inner.comments);
                    body.drawing.extend(
                        inner
                            .drawing
                            .into_iter()
                            .map(|d| format!("{} {d}", attr(v, "name"))),
                    );
                    body.line(line);
                }
            }
            _ => body.line(canon(c, Positions::Skip)),
        }
        if tag(c) == "comment" {
            body.comments.push(text(c).trim().to_owned());
        }
    }
    attributes.sort_unstable();
    for a in attributes {
        body.line(a);
    }
    body.into_part(kind, name)
}

fn read_task(node: Node) -> Part {
    let mut body = Body::default();
    let mut head: Vec<String> = node
        .attributes()
        .filter(|a| a.name() != "task" && !is_volatile(a.name()) && !a.value().is_empty())
        .map(|a| format!("{}: {}", a.name(), a.value()))
        .collect();
    head.sort_unstable();
    for h in head {
        body.line(h);
    }
    let mut runs: Vec<(u32, Node)> = Vec::new();
    for (i, c) in elements(node).filter(|c| tag(*c) != "comment").enumerate() {
        let order = attr(c, "SectionOrder").parse().unwrap_or(i as u32 + 1);
        runs.push((order, c));
    }
    runs.sort_by_key(|r| r.0);
    for (_, c) in runs {
        let mut line = format!("{} {}", tag(c).trim_end_matches("Desc"), attr(c, "name"));
        let mut more: Vec<String> = c
            .attributes()
            .filter(|a| {
                !matches!(a.name(), "name" | "FMName")
                    && !is_volatile(a.name())
                    && !a.value().is_empty()
            })
            .map(|a| format!("{}={}", a.name(), a.value()))
            .collect();
        more.sort_unstable();
        if !more.is_empty() {
            line.push_str(&format!(" ({})", more.join(", ")));
        }
        body.line(line);
    }
    collect_comments(node, &mut body);
    body.into_part(PartKind::Task, attr(node, "task"))
}

/// One line per attribute and text below `node`, with the path to it.
fn flatten(node: Node, path: &str, out: &mut Vec<String>) {
    for a in node.attributes() {
        if !is_volatile(a.name()) && !a.value().trim().is_empty() {
            out.push(format!("{path}.{}: {}", a.name(), a.value()));
        }
    }
    let own = text(node);
    if !own.trim().is_empty() {
        out.push(format!("{path}: {}", own.trim()));
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for c in elements(node) {
        if tag(c) == "entryvalue" {
            out.push(format!("{}: {}", attr(c, "ident"), attr(c, "value")));
            continue;
        }
        let mut step = tag(c).to_owned();
        for id in ["name", "ident", "address", "topoAddress"] {
            if let Some(v) = c.attribute(id) {
                step.push_str(&format!("[{v}]"));
                break;
            }
        }
        let n = seen.entry(step.clone()).or_default();
        *n += 1;
        if *n > 1 {
            step.push_str(&format!("#{n}"));
        }
        flatten(c, &format!("{path}/{step}"), out);
    }
}

fn read_other(node: Node, kind: PartKind, name: &str) -> Part {
    let mut lines = Vec::new();
    flatten(node, name, &mut lines);
    lines.sort_unstable();
    let mut body = Body::default();
    for l in lines {
        body.line(l);
    }
    body.into_part(kind, name)
}

fn read_screen(node: Node) -> Part {
    let mut body = Body::default();
    let mut head: Vec<String> = node
        .attributes()
        .filter(|a| {
            !matches!(a.name(), "name" | "location")
                && !is_volatile(a.name())
                && !a.value().is_empty()
        })
        .map(|a| format!("{}: {}", a.name(), a.value()))
        .collect();
    head.sort_unstable();
    for h in head {
        body.line(h);
    }
    for c in elements(node).filter(|c| tag(*c) != "comment") {
        body.line(canon(c, Positions::Skip));
    }
    collect_comments(node, &mut body);
    body.into_part(PartKind::Screen, attr(node, "name"))
}

fn read_modules(node: Node, path: &str, parts: &mut Vec<Part>) {
    for c in elements(node).filter(|c| tag(*c) == "FMDesc") {
        let mut inner = path.to_owned();
        if attr(c, "FMId") != "ROOT" {
            inner = format!("{path}/{}", attr(c, "name"));
            let mut body = Body::default();
            body.line(format!("path: {inner}"));
            collect_comments(c, &mut body);
            parts.push(body.into_part(PartKind::Module, attr(c, "name")));
        }
        read_modules(c, &inner, parts);
    }
}

/// Reads every part of an exchange file from its root element.
pub fn read_parts(root: Node) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut members = Body::default();
    for c in elements(root) {
        match tag(c) {
            // Who wrote the file and when; the project name and version are compared apart.
            "fileHeader" | "contentHeader" => {}
            "program" | "SFCProgram" | "LL984Program" => parts.extend(read_program(c)),
            "FBSource" => parts.push(read_type(c, PartKind::Dfb, attr(c, "nameOfFBType"))),
            "DDTSource" => parts.push(read_type(c, PartKind::Ddt, attr(c, "DDTName"))),
            "EFSource" => parts.push(read_type(c, PartKind::Library, attr(c, "nameOfEFType"))),
            "EFBSource" => parts.push(read_type(c, PartKind::Library, attr(c, "nameOfEFBType"))),
            "dataBlock" => {
                for v in elements(c) {
                    if tag(v) == "variables" {
                        let mut body = Body::default();
                        read_variable(v, &mut body);
                        parts.push(body.into_part(PartKind::Variable, attr(v, "name")));
                    } else {
                        parts.push(read_other(v, PartKind::Configuration, tag(v)));
                    }
                }
            }
            "logicConf" => {
                for resource in elements(c) {
                    let mut body = Body::default();
                    for a in resource.attributes() {
                        body.line(format!("{}: {}", a.name(), a.value()));
                    }
                    for d in elements(resource) {
                        match tag(d) {
                            "taskDesc" => {
                                for s in elements(d) {
                                    if !attr(s, "FMName").is_empty() {
                                        members.line(format!(
                                            "section {} in {}",
                                            attr(s, "name"),
                                            attr(s, "FMName")
                                        ));
                                    }
                                }
                                parts.push(read_task(d));
                            }
                            "FMDesc" => {}
                            _ => {
                                let mut lines = Vec::new();
                                flatten(d, tag(d), &mut lines);
                                for l in lines {
                                    body.line(l);
                                }
                            }
                        }
                    }
                    read_modules(resource, "", &mut parts);
                    parts.push(body.into_part(PartKind::Configuration, "resource"));
                }
            }
            "animationTable" => {
                parts.push(read_other(c, PartKind::AnimationTable, attr(c, "name")));
            }
            "IOScreen" => {
                for s in c.descendants().filter(|n| tag(*n) == "screen") {
                    parts.push(read_screen(s));
                }
                for m in elements(c).filter(|n| tag(*n) == "message") {
                    parts.push(read_other(m, PartKind::Screen, "messages"));
                }
            }
            "settings" => parts.push(read_other(c, PartKind::Settings, "settings")),
            other => parts.push(read_other(c, PartKind::Configuration, other)),
        }
    }
    if !members.lines.is_empty() {
        members.logic.sort_unstable();
        parts.push(members.into_part(PartKind::Module, "members"));
    }
    parts
}
