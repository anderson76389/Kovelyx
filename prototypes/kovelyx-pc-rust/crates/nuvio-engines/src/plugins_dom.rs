//! Ksoup/jsoup-compatible DOM bridge for plugin `cheerio` (`DomBridge.kt`).
//!
//! Selectors follow jsoup's QueryParser/Evaluator dialect; text() follows jsoup's
//! Element.TextAccumulator; html() follows jsoup's default pretty printer (prettyPrint=true,
//! indentAmount=1, outline=false). Portions are adapted from jsoup 1.22.2 sources
//! (`Parser/TagSet.java`, `Element.java`, `Printer.java`, `QueryParser.java`, `Evaluator.java`).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use ego_tree::NodeRef;
use regex::Regex;
use rquickjs::function::Rest;
use rquickjs::{Ctx, Function, Object, Value};
use scraper::node::Node;
use scraper::{ElementRef, Html, Selector};

const MAX_CACHED_DOCUMENTS: usize = 8;

const BLOCK_TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "frameset",
    "script",
    "noscript",
    "style",
    "meta",
    "link",
    "title",
    "frame",
    "noframes",
    "section",
    "nav",
    "aside",
    "hgroup",
    "header",
    "footer",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "dialog",
    "search",
    "ul",
    "ol",
    "pre",
    "div",
    "blockquote",
    "hr",
    "address",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "dl",
    "dt",
    "dd",
    "li",
    "table",
    "caption",
    "thead",
    "tfoot",
    "tbody",
    "colgroup",
    "col",
    "tr",
    "th",
    "td",
    "details",
    "menu",
    "plaintext",
    "template",
    "article",
    "main",
    "center",
    "dir",
    "applet",
    "marquee",
    "listing",
    "#root",
    "math",
    "svg",
    "femerge",
    "femergenode",
];

const INLINE_TAGS: &[&str] = &[
    "object", "base", "font", "tt", "i", "b", "u", "big", "small", "em", "strong", "dfn", "code", "samp",
    "kbd", "var", "cite", "abbr", "time", "acronym", "mark", "ruby", "rt", "rp", "rtc", "a", "img", "wbr",
    "map", "q", "sub", "sup", "bdo", "iframe", "embed", "span", "input", "select", "textarea", "label",
    "audio", "video", "canvas", "optgroup", "option", "legend", "datalist", "keygen", "output", "progress",
    "meter", "area", "param", "source", "track", "summary", "command", "device", "basefont", "bgsound",
    "menuitem", "data", "bdi", "s", "strike", "nobr", "ins", "del", "button", "picture", "slot", "rb", "mi",
    "mo", "msup", "mn", "mtext", "text",
];

const INLINE_CONTAINER_TAGS: &[&str] = &[
    "title", "p", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "address", "li", "th", "td", "script", "style",
];

const VOID_TAGS: &[&str] = &[
    "meta", "link", "base", "frame", "img", "br", "wbr", "embed", "hr", "input", "keygen", "col", "command",
    "device", "area", "basefont", "bgsound", "menuitem", "param", "source", "track",
];

const PRESERVE_WHITESPACE_TAGS: &[&str] = &["pre", "plaintext", "title", "textarea", "script"];

const BOOLEAN_ATTRIBUTES: &[&str] = &[
    "allowfullscreen",
    "async",
    "autofocus",
    "checked",
    "compact",
    "declare",
    "default",
    "defer",
    "disabled",
    "formnovalidate",
    "hidden",
    "inert",
    "ismap",
    "itemscope",
    "multiple",
    "muted",
    "nohref",
    "noresize",
    "noshade",
    "novalidate",
    "nowrap",
    "open",
    "readonly",
    "required",
    "reversed",
    "seamless",
    "selected",
    "sortable",
    "truespeed",
    "typemustmatch",
];

fn is_block_tag(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

fn is_inline_container(name: &str) -> bool {
    INLINE_CONTAINER_TAGS.contains(&name)
}

fn is_void_tag(name: &str) -> bool {
    VOID_TAGS.contains(&name)
}

fn preserves_whitespace(name: &str) -> bool {
    PRESERVE_WHITESPACE_TAGS.contains(&name)
}

fn is_known_tag(name: &str) -> bool {
    is_block_tag(name) || INLINE_TAGS.contains(&name) || is_void_tag(name)
}

fn is_boolean_attribute(name: &str) -> bool {
    BOOLEAN_ATTRIBUTES.contains(&name.to_lowercase().as_str())
}

fn tag_name(element: ElementRef<'_>) -> &str {
    element.value().name()
}

fn node_tag_name(node: NodeRef<'_, Node>) -> Option<&str> {
    match node.value() {
        Node::Element(element) => Some(element.name()),
        _ => None,
    }
}

fn is_blank_text(node: NodeRef<'_, Node>) -> bool {
    match node.value() {
        Node::Text(text) => text
            .text
            .chars()
            .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\u{c}' | '\r')),
        _ => false,
    }
}

fn has_child_blocks(element: ElementRef<'_>) -> bool {
    element
        .child_elements()
        .take(5)
        .any(|child| is_block_tag(tag_name(child)) || !is_known_tag(tag_name(child)))
}

fn has_non_text_nodes(element: ElementRef<'_>) -> bool {
    element
        .children()
        .take(5)
        .any(|child| !matches!(child.value(), Node::Text(_)))
}

/// jsoup `Printer.Pretty.isBlockEl`.
fn is_block_el(node: NodeRef<'_, Node>, root: Option<NodeRef<'_, Node>>) -> bool {
    let Some(name) = node_tag_name(node) else {
        return false;
    };
    if name == "br" {
        return true;
    }
    if is_block_tag(name) {
        return true;
    }
    if !is_known_tag(name) {
        let parent_is_document = node
            .parent()
            .is_some_and(|parent| matches!(parent.value(), Node::Document | Node::Fragment));
        let child_blocks = ElementRef::wrap(node).is_some_and(has_child_blocks);
        return parent_is_document || child_blocks || root == Some(node);
    }
    false
}

fn previous_nonblank(node: NodeRef<'_, Node>) -> Option<NodeRef<'_, Node>> {
    let mut prev = node.prev_sibling();
    while let Some(candidate) = prev {
        if is_blank_text(candidate) {
            prev = candidate.prev_sibling();
        } else {
            return Some(candidate);
        }
    }
    None
}

fn next_nonblank(node: Option<NodeRef<'_, Node>>) -> Option<NodeRef<'_, Node>> {
    let mut current = node;
    while let Some(candidate) = current {
        if is_blank_text(candidate) {
            current = candidate.next_sibling();
        } else {
            return Some(candidate);
        }
    }
    None
}

fn should_indent(
    node: Option<NodeRef<'_, Node>>,
    root: Option<NodeRef<'_, Node>>,
    preserve_whitespace: bool,
) -> bool {
    let Some(node) = node else {
        return false;
    };
    if root == Some(node) || preserve_whitespace || is_blank_text(node) {
        return false;
    }
    if is_block_el(node, root) {
        return true;
    }
    let prev_sib = previous_nonblank(node);
    if prev_sib.is_some_and(|prev| is_block_el(prev, root)) {
        return true;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let Some(parent_el) = ElementRef::wrap(parent) else {
        return false;
    };
    if !is_block_el(parent, root)
        || is_inline_container(tag_name(parent_el))
        || !has_non_text_nodes(parent_el)
    {
        return false;
    }
    match prev_sib {
        None => true,
        Some(prev) => {
            let is_text = matches!(prev.value(), Node::Text(_));
            let prev_is_element = matches!(prev.value(), Node::Element(_));
            !is_text && (is_block_el(prev, root) || !prev_is_element)
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push(' ');
    }
}

fn escape_html_text(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(ch),
        }
    }
}

fn escape_attr(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(ch),
        }
    }
}

/// jsoup Entities.Normalise for pretty-print text: collapses ASCII whitespace but preserves NBSP.
fn normalise_pretty_whitespace(value: &str, strip_leading: bool) -> String {
    let mut out = String::new();
    let mut last_was_space = false;
    let mut reached_non_white = false;
    for ch in value.chars() {
        match ch {
            ' ' | '\t' | '\n' | '\u{c}' | '\r' => {
                if (strip_leading && !reached_non_white) || last_was_space {
                    continue;
                }
                out.push(' ');
                last_was_space = true;
            }
            '\u{200b}' | '\u{ad}' => {}
            _ => {
                out.push(ch);
                last_was_space = false;
                reached_non_white = true;
            }
        }
    }
    out
}

fn current_depth_preserves(node: NodeRef<'_, Node>) -> bool {
    let mut current = Some(node);
    while let Some(node) = current {
        if let Some(name) = node_tag_name(node)
            && preserves_whitespace(name)
        {
            return true;
        }
        current = node.parent();
    }
    false
}

fn text_trim_options(node: NodeRef<'_, Node>, root: Option<NodeRef<'_, Node>>) -> (bool, bool) {
    let Some(parent) = node.parent() else {
        return (false, false);
    };
    if !is_block_el(parent, root) {
        return (false, false);
    }
    let mut trim_leading = false;
    let mut trim_trailing = false;
    let prev = node.prev_sibling();
    let prev_is_inline_element = prev.is_some_and(|candidate| {
        matches!(candidate.value(), Node::Element(_)) && !is_block_el(candidate, root)
    });
    if !prev_is_inline_element
        && (prev.is_none()
            || (!matches!(prev.unwrap().value(), Node::Text(_)) && should_indent(prev, root, false)))
    {
        trim_leading = true;
    }
    let next = node.next_sibling();
    let next_needs_indent = next.is_some_and(|candidate| {
        !matches!(candidate.value(), Node::Text(_)) && should_indent(Some(candidate), root, false)
    });
    if next.is_none() || next_needs_indent {
        trim_trailing = true;
    } else {
        let next_nonblank = next_nonblank(next);
        if let Some(candidate) = next_nonblank
            && let Node::Text(text) = candidate.value()
            && text
                .text
                .chars()
                .next()
                .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\u{c}' | '\r'))
        {
            trim_trailing = true;
        }
    }
    (trim_leading, trim_trailing)
}

fn trim_text_options(value: &str, trim_leading: bool, trim_trailing: bool) -> &str {
    let mut start = 0;
    let mut end = value.len();
    if trim_leading {
        while start < end {
            let ch = value[start..].chars().next().unwrap();
            if matches!(ch, ' ' | '\t' | '\n' | '\u{c}' | '\r') {
                start += ch.len_utf8();
            } else {
                break;
            }
        }
    }
    if trim_trailing {
        while end > start {
            let ch = value[..end].chars().next_back().unwrap();
            if matches!(ch, ' ' | '\t' | '\n' | '\u{c}' | '\r') {
                end -= ch.len_utf8();
            } else {
                break;
            }
        }
    }
    &value[start..end]
}

fn pretty_node(
    node: NodeRef<'_, Node>,
    depth: usize,
    root: Option<NodeRef<'_, Node>>,
    preserve_whitespace: bool,
    out: &mut String,
) {
    match node.value() {
        Node::Text(text) => {
            let mut preserve = preserve_whitespace || current_depth_preserves(node);
            let raw: &str = &text.text;
            let raw_parent = node.parent().and_then(node_tag_name).unwrap_or("");
            if raw_parent == "script" || raw_parent == "style" {
                preserve = true;
            }
            if preserve {
                out.push_str(raw);
                return;
            }
            let (trim_leading, trim_trailing) = text_trim_options(node, root);
            let normalised = normalise_pretty_whitespace(raw, trim_leading);
            let trimmed = trim_text_options(&normalised, false, trim_trailing);
            if node.parent().is_some_and(|parent| {
                is_block_el(parent, root)
                    && !trimmed.is_empty()
                    && should_indent(Some(node), root, preserve_whitespace)
            }) {
                indent(out, depth);
            }
            escape_html_text(trimmed, out);
        }
        Node::Element(element) => {
            let name = element.name();
            let preserve = preserve_whitespace || preserves_whitespace(name);
            if should_indent(Some(node), root, preserve_whitespace) {
                indent(out, depth);
            }
            out.push('<');
            out.push_str(name);
            for (attr_name, attr_value) in element.attrs() {
                out.push(' ');
                out.push_str(attr_name);
                let key = attr_name;
                let collapsed = attr_value.is_empty()
                    || (attr_value.eq_ignore_ascii_case(key) && is_boolean_attribute(key));
                if !collapsed {
                    out.push_str("=\"");
                    escape_attr(attr_value, out);
                    out.push('"');
                }
            }
            let children: Vec<NodeRef<'_, Node>> = node.children().collect();
            if children.is_empty() {
                if is_void_tag(name) {
                    out.push('>');
                } else {
                    out.push_str("></");
                    out.push_str(name);
                    out.push('>');
                }
                return;
            }
            out.push('>');
            let first_child = node.children().next();
            for child in &children {
                pretty_node(
                    *child,
                    depth + 1,
                    root,
                    preserve || current_depth_preserves(node),
                    out,
                );
            }
            if should_indent(next_nonblank(first_child), root, preserve_whitespace) {
                indent(out, depth);
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
        }
        _ => {}
    }
}

fn pretty_children(parent: NodeRef<'_, Node>, root: Option<NodeRef<'_, Node>>) -> String {
    let mut out = String::new();
    let preserve = current_depth_preserves(parent);
    for child in parent.children() {
        pretty_node(child, 0, root, preserve, &mut out);
    }
    out.trim().to_owned()
}

fn pretty_inner_html(element: ElementRef<'_>) -> String {
    let root = Some(*element);
    pretty_children(*element, root)
}

fn pretty_document_html(document: &Html) -> String {
    let root = document.tree.root();
    pretty_children(root, None)
}

// ---- Element.text() (jsoup TextAccumulator) ----

fn ends_with_space(accum: &str) -> bool {
    accum.ends_with(' ')
}

fn append_normalized_text(accum: &mut String, node: NodeRef<'_, Node>) {
    let Node::Text(text) = node.value() else {
        return;
    };
    if current_depth_preserves(node) {
        accum.push_str(&text.text);
        return;
    }
    let strip_leading = ends_with_space(accum);
    let mut last_was_space = strip_leading;
    let mut reached_non_white = false;
    for ch in text.text.chars() {
        match ch {
            ' ' | '\t' | '\n' | '\u{c}' | '\r' | '\u{a0}' => {
                if (strip_leading && !reached_non_white) || last_was_space {
                    continue;
                }
                accum.push(' ');
                last_was_space = true;
            }
            '\u{200b}' | '\u{ad}' => {}
            _ => {
                accum.push(ch);
                last_was_space = false;
                reached_non_white = true;
            }
        }
    }
}

fn needs_leading_text_separator(element: ElementRef<'_>) -> bool {
    let name = tag_name(element);
    // jsoup 1.22.1 Element.TextAccumulator: block tags and <br> only.
    is_block_tag(name) || name == "br"
}

fn needs_trailing_text_separator(element: ElementRef<'_>) -> bool {
    let name = tag_name(element);
    // jsoup 1.22.1: `!element.tag.isInline()` (block tags only; TextBoundary/hasBlockChild
    // separators were added in 1.22.2, not present in Ksoup 0.2.6).
    is_block_tag(name)
}

fn visit_jsoup_text(node: NodeRef<'_, Node>, accum: &mut String) {
    if matches!(node.value(), Node::Text(_)) {
        append_normalized_text(accum, node);
        return;
    }
    if let Some(element) = ElementRef::wrap(node) {
        if !accum.is_empty() && needs_leading_text_separator(element) && !ends_with_space(accum) {
            accum.push(' ');
        }
        for child in node.children() {
            visit_jsoup_text(child, accum);
        }
        let next = node.next_sibling();
        let next_is_inline_or_text = next.is_some_and(|sibling| match sibling.value() {
            Node::Text(_) => true,
            Node::Element(element) => INLINE_TAGS.contains(&element.name()),
            _ => false,
        });
        if needs_trailing_text_separator(element) && next_is_inline_or_text && !ends_with_space(accum) {
            accum.push(' ');
        }
    } else {
        for child in node.children() {
            visit_jsoup_text(child, accum);
        }
    }
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut accum = String::new();
    visit_jsoup_text(*element, &mut accum);
    accum.trim_matches(|ch: char| ch <= ' ').to_owned()
}

fn jsoup_own_text(element: ElementRef<'_>) -> String {
    let mut accum = String::new();
    for child in element.children() {
        if matches!(child.value(), Node::Text(_)) {
            append_normalized_text(&mut accum, child);
        }
    }
    accum.trim_matches(|ch: char| ch <= ' ').to_owned()
}

fn whole_text_raw(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    for node in element.descendants() {
        match node.value() {
            Node::Text(text) => out.push_str(&text.text),
            _ => {
                if node_tag_name(node) == Some("br") {
                    out.push('\n');
                }
            }
        }
    }
    out
}

// ---- jsoup selector engine ----

#[derive(Clone, Debug)]
enum JsoupPredicate {
    AttrPrefix(String),
    AttrRegex(String, Regex),
    Eq(i32),
    Lt(i32),
    Gt(i32),
    Has(String),
    Not(String),
    Contains(String),
    ContainsOwn(String),
    ContainsData(String),
    ContainsWholeText(String),
    Matches(Regex),
    MatchesOwn(Regex),
    MatchText,
}

#[derive(Clone, Debug)]
struct CompoundSelector {
    base: Option<Selector>,
    predicates: Vec<JsoupPredicate>,
}

#[derive(Clone, Debug)]
struct ComplexSelector {
    compounds: Vec<CompoundSelector>,
    relations: Vec<char>,
}

fn split_top_level(input: &str, separators: &[char]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in input.chars() {
        if let Some(active_quote) = quote {
            current.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == active_quote {
                quote = None;
            }
            continue;
        }
        match ch {
            '[' | '(' => {
                depth += 1;
                current.push(ch);
            }
            ']' | ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            value if depth == 0 && separators.contains(&value) => {
                if !current.trim().is_empty() {
                    parts.push(current.trim().to_owned());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_owned());
    }
    parts
}

fn parse_selector_group(selector: &str) -> Option<Vec<ComplexSelector>> {
    let mut complexes = Vec::new();
    for group in split_top_level(selector, &[',']) {
        let complex = parse_complex_selector(&group)?;
        complexes.push(complex);
    }
    (!complexes.is_empty()).then_some(complexes)
}

fn parse_complex_selector(selector: &str) -> Option<ComplexSelector> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut compounds_text: Vec<String> = Vec::new();
    let mut relations: Vec<char> = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut pending_relation: Option<char> = None;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active_quote) = quote {
            current.push(ch);
            if ch == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        match ch {
            '[' | '(' => {
                depth += 1;
                current.push(ch);
            }
            ']' | ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            '>' | '+' | '~' if depth == 0 => {
                if !current.trim().is_empty() {
                    compounds_text.push(current.trim().to_owned());
                    current.clear();
                }
                pending_relation = Some(ch);
            }
            ' ' if depth == 0 => {
                if !current.trim().is_empty() {
                    compounds_text.push(current.trim().to_owned());
                    current.clear();
                    if pending_relation.is_none() {
                        pending_relation = Some(' ');
                    }
                } else if !compounds_text.is_empty() && pending_relation.is_none() {
                    pending_relation = Some(' ');
                }
                if let Some(relation) = pending_relation.take()
                    && (!relations.is_empty()
                        || compounds_text.len() > 1
                        || relations.len() < compounds_text.len())
                {
                    relations.push(relation);
                }
            }
            _ => current.push(ch),
        }
        index += 1;
    }
    if !current.trim().is_empty() {
        compounds_text.push(current.trim().to_owned());
    }
    if compounds_text.len() != relations.len() + 1 {
        // Rebuild relations strictly by splitting once more with a simpler pass.
        return parse_complex_selector_strict(trimmed);
    }
    let compounds = compounds_text
        .iter()
        .map(|text| parse_compound_selector(text))
        .collect::<Option<Vec<_>>>()?;
    Some(ComplexSelector { compounds, relations })
}

fn parse_complex_selector_strict(trimmed: &str) -> Option<ComplexSelector> {
    let mut compounds_text: Vec<String> = Vec::new();
    let mut relations: Vec<char> = Vec::new();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(active_quote) = quote {
            current.push(ch);
            if ch == active_quote {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '[' | '(' => {
                depth += 1;
                current.push(ch);
            }
            ']' | ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
            }
            '>' | '+' | '~' if depth == 0 => {
                if !current.trim().is_empty() {
                    compounds_text.push(current.trim().to_owned());
                    current.clear();
                }
                while relations.len() + 1 < compounds_text.len() {
                    relations.push(' ');
                }
                relations.push(ch);
                i += 1;
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
                continue;
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.trim().is_empty() {
                    compounds_text.push(current.trim().to_owned());
                    current.clear();
                    relations.push(' ');
                }
                i += 1;
                continue;
            }
            _ => current.push(ch),
        }
        i += 1;
    }
    if !current.trim().is_empty() {
        compounds_text.push(current.trim().to_owned());
    }
    // Remove duplicate relations created by whitespace before/after explicit combinators.
    while relations.len() >= compounds_text.len() && !relations.is_empty() {
        relations.pop();
    }
    if compounds_text.len() != relations.len() + 1 {
        return None;
    }
    let compounds = compounds_text
        .iter()
        .map(|text| parse_compound_selector(text))
        .collect::<Option<Vec<_>>>()?;
    Some(ComplexSelector { compounds, relations })
}

fn parse_bracket_content(content: &str) -> Option<JsoupPredicate> {
    let content = content.trim();
    if let Some(prefix) = content.strip_prefix('^') {
        return Some(JsoupPredicate::AttrPrefix(prefix.trim().to_owned()));
    }
    // jsoup `[attr~=regex]`: regex match on the attribute value.
    let chars: Vec<char> = content.chars().collect();
    let mut quote: Option<char> = None;
    let mut i = 0usize;
    while i + 1 < chars.len() {
        let ch = chars[i];
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            i += 1;
            continue;
        }
        if ch == '~' && chars[i + 1] == '=' {
            let name = chars[..i].iter().collect::<String>().trim().to_owned();
            let raw = chars[i + 2..].iter().collect::<String>().trim().to_owned();
            let pattern = raw
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .or_else(|| raw.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')))
                .unwrap_or(&raw)
                .to_owned();
            let regex = Regex::new(&pattern).ok()?;
            return Some(JsoupPredicate::AttrRegex(name, regex));
        }
        i += 1;
    }
    None
}

fn parse_pseudo(name: &str, raw_arg: Option<&str>) -> Option<Option<JsoupPredicate>> {
    let unquote = |value: &str| -> String {
        let trimmed = value.trim();
        trimmed
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .or_else(|| {
                trimmed
                    .strip_prefix('\'')
                    .and_then(|inner| inner.strip_suffix('\''))
            })
            .unwrap_or(trimmed)
            .to_owned()
    };
    match name {
        "eq" | "lt" | "gt" => {
            let value = raw_arg?.trim().parse::<i32>().ok()?;
            Some(Some(match name {
                "eq" => JsoupPredicate::Eq(value),
                "lt" => JsoupPredicate::Lt(value),
                _ => JsoupPredicate::Gt(value),
            }))
        }
        "has" => Some(Some(JsoupPredicate::Has(unquote(raw_arg?)))),
        "not" => Some(Some(JsoupPredicate::Not(unquote(raw_arg?)))),
        "contains" => Some(Some(JsoupPredicate::Contains(unquote(raw_arg?)))),
        "containsOwn" => Some(Some(JsoupPredicate::ContainsOwn(unquote(raw_arg?)))),
        "containsData" => Some(Some(JsoupPredicate::ContainsData(unquote(raw_arg?)))),
        "containsWholeText" => Some(Some(JsoupPredicate::ContainsWholeText(unquote(raw_arg?)))),
        "matches" => Some(Some(JsoupPredicate::Matches(
            Regex::new(&unquote(raw_arg?)).ok()?,
        ))),
        "matchesOwn" => Some(Some(JsoupPredicate::MatchesOwn(
            Regex::new(&unquote(raw_arg?)).ok()?,
        ))),
        "matchText" => Some(Some(JsoupPredicate::MatchText)),
        _ => None,
    }
}

fn parse_compound_selector(text: &str) -> Option<CompoundSelector> {
    let chars: Vec<char> = text.chars().collect();
    let mut base = String::new();
    let mut predicates = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' {
            let start = i;
            let mut quote: Option<char> = None;
            i += 1;
            while i < chars.len() {
                let c = chars[i];
                if let Some(active) = quote {
                    if c == active {
                        quote = None;
                    }
                } else if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c == ']' {
                    break;
                }
                i += 1;
            }
            if i >= chars.len() {
                return None;
            }
            let inner: String = chars[start + 1..i].iter().collect();
            if let Some(predicate) = parse_bracket_content(&inner) {
                predicates.push(predicate);
            } else {
                base.push('[');
                base.push_str(&inner);
                base.push(']');
            }
            i += 1;
            continue;
        }
        if ch == ':' {
            // Pseudo-class/element: parse name and optional balanced argument.
            let start = i;
            i += 1;
            let name_start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '-' || chars[i] == '_')
            {
                i += 1;
            }
            let name: String = chars[name_start..i].iter().collect();
            let mut arg: Option<String> = None;
            if i < chars.len() && chars[i] == '(' {
                let arg_start = i;
                let mut depth = 0usize;
                let mut quote: Option<char> = None;
                while i < chars.len() {
                    let c = chars[i];
                    if let Some(active) = quote {
                        if c == active {
                            quote = None;
                        }
                    } else if c == '\'' || c == '"' {
                        quote = Some(c);
                    } else if c == '(' {
                        depth += 1;
                    } else if c == ')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    i += 1;
                }
                if i >= chars.len() {
                    return None;
                }
                arg = Some(chars[arg_start + 1..i].iter().collect());
                i += 1;
            }
            if let Some(Some(predicate)) = parse_pseudo(&name, arg.as_deref()) {
                predicates.push(predicate);
            } else {
                // Keep standard selectors (first-child, nth-child, empty, root, :not(simple), ...)
                // for the CSS engine.
                let original: String = chars[start..i].iter().collect();
                base.push_str(&original);
            }
            continue;
        }
        let mut quote: Option<char> = None;
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
        }
        base.push(ch);
        i += 1;
        if let Some(active) = quote {
            while i < chars.len() {
                let c = chars[i];
                base.push(c);
                i += 1;
                if c == active {
                    break;
                }
            }
        }
    }
    let base = if base.trim().is_empty() {
        None
    } else {
        Some(Selector::parse(base.trim()).ok()?)
    };
    Some(CompoundSelector { base, predicates })
}

fn element_sibling_index(element: ElementRef<'_>) -> i32 {
    let mut index = 0;
    let mut sibling = element.prev_sibling();
    while let Some(node) = sibling {
        if matches!(node.value(), Node::Element(_)) {
            index += 1;
        }
        sibling = node.prev_sibling();
    }
    index
}

fn is_descendant_or_self(element: ElementRef<'_>, ancestor: ElementRef<'_>) -> bool {
    let ancestor_id = ancestor.id();
    let mut current = Some(*element);
    while let Some(node) = current {
        if node.id() == ancestor_id {
            return true;
        }
        current = node.parent();
    }
    false
}

fn element_own_text_normalized(element: ElementRef<'_>) -> String {
    jsoup_own_text(element).to_lowercase()
}

fn normalized_lower_text(element: ElementRef<'_>) -> String {
    jsoup_text(element).to_lowercase()
}

fn contains_whole_text(element: ElementRef<'_>, needle: &str) -> bool {
    whole_text_raw(element).contains(needle)
}

fn contains_data(element: ElementRef<'_>, needle: &str) -> bool {
    let mut data = String::new();
    for node in element.descendants() {
        if let Node::Text(text) = node.value() {
            data.push_str(&text.text);
        }
    }
    data.to_lowercase().contains(&needle.to_lowercase())
}

fn compound_matches(document: &Html, element: ElementRef<'_>, compound: &CompoundSelector) -> bool {
    if let Some(base) = &compound.base
        && !base.matches(&element)
    {
        return false;
    }
    for predicate in &compound.predicates {
        match predicate {
            JsoupPredicate::AttrPrefix(prefix) => {
                if !element
                    .value()
                    .attrs()
                    .any(|(name, _)| name.starts_with(prefix.as_str()))
                {
                    return false;
                }
            }
            JsoupPredicate::AttrRegex(name, regex) => {
                if !element.attr(name).is_some_and(|value| regex.is_match(value)) {
                    return false;
                }
            }
            JsoupPredicate::Eq(value) => {
                if element_sibling_index(element) != *value {
                    return false;
                }
            }
            JsoupPredicate::Lt(value) => {
                if element_sibling_index(element) >= *value {
                    return false;
                }
            }
            JsoupPredicate::Gt(value) => {
                if element_sibling_index(element) <= *value {
                    return false;
                }
            }
            JsoupPredicate::Has(inner) => {
                let Some(inner_group) = parse_selector_group(inner) else {
                    return false;
                };
                let has_descendant = document
                    .tree
                    .root()
                    .descendants()
                    .filter_map(ElementRef::wrap)
                    .filter(|candidate| candidate.id() != element.id())
                    .filter(|candidate| is_descendant_or_self(*candidate, element))
                    .any(|candidate| {
                        inner_group
                            .iter()
                            .any(|complex| complex_matches(document, candidate, complex))
                    });
                if !has_descendant {
                    return false;
                }
            }
            JsoupPredicate::Not(inner) => {
                let Some(inner_group) = parse_selector_group(inner) else {
                    return true;
                };
                if inner_group
                    .iter()
                    .any(|complex| complex_matches(document, element, complex))
                {
                    return false;
                }
            }
            JsoupPredicate::Contains(needle) => {
                if !normalized_lower_text(element).contains(&needle.to_lowercase()) {
                    return false;
                }
            }
            JsoupPredicate::ContainsOwn(needle) => {
                if !element_own_text_normalized(element).contains(&needle.to_lowercase()) {
                    return false;
                }
            }
            JsoupPredicate::ContainsData(needle) => {
                if !contains_data(element, needle) {
                    return false;
                }
            }
            JsoupPredicate::ContainsWholeText(needle) => {
                if !contains_whole_text(element, needle) {
                    return false;
                }
            }
            JsoupPredicate::Matches(regex) => {
                if !regex.is_match(&jsoup_text(element)) {
                    return false;
                }
            }
            JsoupPredicate::MatchesOwn(regex) => {
                if !regex.is_match(&jsoup_own_text(element)) {
                    return false;
                }
            }
            JsoupPredicate::MatchText => {
                // jsoup's MatchText directive wraps text nodes into pseudo-text elements and
                // returns false for regular elements; scraper does not model those pseudo nodes.
                return false;
            }
        }
    }
    true
}

fn prev_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut sibling = element.prev_sibling();
    while let Some(node) = sibling {
        if let Some(element) = ElementRef::wrap(node) {
            return Some(element);
        }
        sibling = node.prev_sibling();
    }
    None
}

fn next_element_sibling(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    let mut sibling = element.next_sibling();
    while let Some(node) = sibling {
        if let Some(element) = ElementRef::wrap(node) {
            return Some(element);
        }
        sibling = node.next_sibling();
    }
    None
}

fn complex_matches(document: &Html, element: ElementRef<'_>, complex: &ComplexSelector) -> bool {
    fn match_at(document: &Html, element: ElementRef<'_>, complex: &ComplexSelector, index: usize) -> bool {
        if !compound_matches(document, element, &complex.compounds[index]) {
            return false;
        }
        if index == 0 {
            return true;
        }
        let relation = complex.relations[index - 1];
        match relation {
            '>' => element
                .parent()
                .and_then(ElementRef::wrap)
                .is_some_and(|parent| match_at(document, parent, complex, index - 1)),
            ' ' => {
                let mut current = element.parent().and_then(ElementRef::wrap);
                while let Some(parent) = current {
                    if match_at(document, parent, complex, index - 1) {
                        return true;
                    }
                    current = parent.parent().and_then(ElementRef::wrap);
                }
                false
            }
            '+' => prev_element_sibling(element)
                .is_some_and(|sibling| match_at(document, sibling, complex, index - 1)),
            '~' => {
                let mut current = prev_element_sibling(element);
                while let Some(sibling) = current {
                    if match_at(document, sibling, complex, index - 1) {
                        return true;
                    }
                    current = prev_element_sibling(sibling);
                }
                false
            }
            _ => false,
        }
    }
    match_at(document, element, complex, complex.compounds.len() - 1)
}

fn evaluate_selector(
    document: &Html,
    scope: Option<ElementRef<'_>>,
    selector: &str,
) -> Option<Vec<ego_tree::NodeId>> {
    let groups = parse_selector_group(selector)?;
    let mut matches = Vec::new();
    for candidate in document.tree.root().descendants().filter_map(ElementRef::wrap) {
        if let Some(scope) = scope
            && !is_descendant_or_self(candidate, scope)
        {
            continue;
        }
        if groups
            .iter()
            .any(|complex| complex_matches(document, candidate, complex))
        {
            matches.push(candidate.id());
        }
    }
    Some(matches)
}

struct DomState {
    documents: HashMap<String, Html>,
    elements: HashMap<String, (String, ego_tree::NodeId)>,
    loaded_document_ids: VecDeque<String>,
    next_document_id: u64,
}

impl DomState {
    fn new() -> Self {
        Self {
            documents: HashMap::new(),
            elements: HashMap::new(),
            loaded_document_ids: VecDeque::new(),
            next_document_id: 0,
        }
    }

    fn evict_oldest_documents(&mut self) {
        while self.loaded_document_ids.len() > MAX_CACHED_DOCUMENTS {
            if let Some(evicted) = self.loaded_document_ids.pop_front() {
                self.documents.remove(&evicted);
                let prefix = format!("{evicted}:");
                self.elements.retain(|key, _| !key.starts_with(&prefix));
            }
        }
    }

    fn register_nodes(&mut self, doc_id: &str, prefix: &str, node_ids: Vec<ego_tree::NodeId>) -> Vec<String> {
        node_ids
            .into_iter()
            .enumerate()
            .map(|(index, node_id)| {
                let id = format!("{doc_id}:{prefix}:{index}:{node_id:?}");
                self.elements.insert(id.clone(), (doc_id.to_owned(), node_id));
                id
            })
            .collect()
    }
}

pub(crate) fn register_dom<'js>(ctx: &Ctx<'js>, globals: &Object<'js>) -> rquickjs::Result<()> {
    let state = Rc::new(RefCell::new(DomState::new()));

    globals.set(
        "__cheerio_load",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            move |args: Rest<Value>| -> String {
                let html = crate::plugins::arg_string(&args.0, 0);
                let mut state = state.borrow_mut();
                let id = format!("doc_{}_{}", state.next_document_id, rand::random::<u32>());
                state.next_document_id += 1;
                state.documents.insert(id.clone(), Html::parse_document(&html));
                state.loaded_document_ids.push_back(id.clone());
                state.evict_oldest_documents();
                id
            }
        })?,
    )?;

    globals.set(
        "__cheerio_select",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            move |args: Rest<Value>| -> String {
                let doc_id = crate::plugins::arg_string(&args.0, 0);
                let selector = crate::plugins::arg_string(&args.0, 1);
                if selector.is_empty() {
                    return "[]".into();
                }
                let mut state = state.borrow_mut();
                let Some(document) = state.documents.get(&doc_id) else {
                    return "[]".into();
                };
                let Some(node_ids) = evaluate_selector(document, None, &selector) else {
                    return "[]".into();
                };
                let ids = state.register_nodes(&doc_id, "", node_ids);
                serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into())
            }
        })?,
    )?;

    globals.set(
        "__cheerio_find",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            move |args: Rest<Value>| -> String {
                let element_id = crate::plugins::arg_string(&args.0, 1);
                let selector = crate::plugins::arg_string(&args.0, 2);
                let mut state = state.borrow_mut();
                let Some((doc_id, scope_node_id)) = state.elements.get(&element_id).cloned() else {
                    return "[]".into();
                };
                let Some(document) = state.documents.get(&doc_id) else {
                    return "[]".into();
                };
                let Some(scope) = document.tree.get(scope_node_id).and_then(ElementRef::wrap) else {
                    return "[]".into();
                };
                // jsoup Element.select includes the context element itself.
                let Some(node_ids) = evaluate_selector(document, Some(scope), &selector) else {
                    return "[]".into();
                };
                let ids = state.register_nodes(&doc_id, "find", node_ids);
                serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into())
            }
        })?,
    )?;

    globals.set(
        "__cheerio_text",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            move |args: Rest<Value>| -> String {
                let element_ids = crate::plugins::arg_string(&args.0, 1);
                let state = state.borrow();
                element_ids
                    .split(',')
                    .filter(|id| !id.is_empty())
                    .filter_map(|id| {
                        let (doc_id, node_id) = state.elements.get(id)?;
                        let document = state.documents.get(doc_id)?;
                        let element = document.tree.get(*node_id).and_then(ElementRef::wrap)?;
                        Some(jsoup_text(element))
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            }
        })?,
    )?;

    let element_html = Rc::new(move |state: &Rc<RefCell<DomState>>, element_id: &str| -> String {
        let state = state.borrow();
        state
            .elements
            .get(element_id)
            .and_then(|(doc_id, node_id)| {
                let document = state.documents.get(doc_id)?;
                let element = document.tree.get(*node_id).and_then(ElementRef::wrap)?;
                Some(pretty_inner_html(element))
            })
            .unwrap_or_default()
    });

    globals.set(
        "__cheerio_html",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            let element_html = Rc::clone(&element_html);
            move |args: Rest<Value>| -> String {
                let doc_id = crate::plugins::arg_string(&args.0, 0);
                let element_id = crate::plugins::arg_string(&args.0, 1);
                if element_id.is_empty() {
                    let state = state.borrow();
                    state
                        .documents
                        .get(&doc_id)
                        .map(pretty_document_html)
                        .unwrap_or_default()
                } else {
                    element_html(&state, &element_id)
                }
            }
        })?,
    )?;

    globals.set(
        "__cheerio_inner_html",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            let element_html = Rc::clone(&element_html);
            move |args: Rest<Value>| -> String {
                let element_id = crate::plugins::arg_string(&args.0, 1);
                element_html(&state, &element_id)
            }
        })?,
    )?;

    globals.set(
        "__cheerio_attr",
        Function::new(ctx.clone(), {
            let state = Rc::clone(&state);
            move |args: Rest<Value>| -> String {
                let element_id = crate::plugins::arg_string(&args.0, 1);
                let attr_name = crate::plugins::arg_string(&args.0, 2);
                let state = state.borrow();
                let value = state
                    .elements
                    .get(&element_id)
                    .and_then(|(doc_id, node_id)| {
                        let document = state.documents.get(doc_id)?;
                        let element = document.tree.get(*node_id).and_then(ElementRef::wrap)?;
                        if let Some(raw_name) = attr_name.strip_prefix("abs:") {
                            return match element.attr(raw_name) {
                                // Ksoup.parse(html) has an empty baseUri; jsoup's absUrl only
                                // resolves absolute URLs in that case.
                                Some(value)
                                    if value.starts_with("http://") || value.starts_with("https://") =>
                                {
                                    Some(value.to_owned())
                                }
                                _ => Some(String::new()),
                            };
                        }
                        element.attr(&attr_name).map(str::to_owned)
                    })
                    .unwrap_or_default();
                if value.is_empty() {
                    "__UNDEFINED__".into()
                } else {
                    value
                }
            }
        })?,
    )?;

    for (function_name, forward) in [("__cheerio_next", true), ("__cheerio_prev", false)] {
        globals.set(
            function_name,
            Function::new(ctx.clone(), {
                let state = Rc::clone(&state);
                move |args: Rest<Value>| -> String {
                    let element_id = crate::plugins::arg_string(&args.0, 1);
                    let mut state = state.borrow_mut();
                    let Some((doc_id, node_id)) = state.elements.get(&element_id).cloned() else {
                        return "__NONE__".into();
                    };
                    let sibling_id = {
                        let Some(document) = state.documents.get(&doc_id) else {
                            return "__NONE__".into();
                        };
                        let Some(element) = document.tree.get(node_id).and_then(ElementRef::wrap) else {
                            return "__NONE__".into();
                        };
                        let sibling = if forward {
                            next_element_sibling(element)
                        } else {
                            prev_element_sibling(element)
                        };
                        let Some(sibling) = sibling else {
                            return "__NONE__".into();
                        };
                        sibling.id()
                    };
                    let ids = state.register_nodes(
                        &doc_id,
                        if forward { "next" } else { "prev" },
                        vec![sibling_id],
                    );
                    ids.into_iter().next().unwrap_or_else(|| "__NONE__".into())
                }
            })?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Html {
        Html::parse_document(html)
    }

    #[test]
    fn jsoup_text_and_pretty_html_match_reference_fixtures() {
        let document = parse(
            r#"<div id="a"><a class="x" href="/1">First <span>Link</span></a><a class="x" href="/2">Second</a><p data-k="v">Hello <b>World</b></p><p>a</p><p>b</p>x<br>y</div>"#,
        );
        let div = document
            .select(&Selector::parse("div#a").unwrap())
            .next()
            .unwrap();
        assert_eq!(jsoup_text(div), "First LinkSecond Hello World a b x y");
        assert_eq!(
            pretty_inner_html(div),
            "<a class=\"x\" href=\"/1\">First <span>Link</span></a><a class=\"x\" href=\"/2\">Second</a>\n<p data-k=\"v\">Hello <b>World</b></p>\n<p>a</p>\n<p>b</p>\nx\n<br>\ny"
        );
        let document2 = parse(
            "<div><p>  Hello\n   <b>World</b> &nbsp; &amp; <br> next </p><ul><li>one</li><li>two</li></ul></div>",
        );
        let div2 = document2.select(&Selector::parse("div").unwrap()).next().unwrap();
        assert_eq!(
            pretty_inner_html(div2),
            "<p>Hello <b>World</b> &nbsp; &amp;\n <br>\n next</p>\n<ul>\n <li>one</li>\n <li>two</li>\n</ul>"
        );
        let p2 = div2.select(&Selector::parse("p").unwrap()).next().unwrap();
        assert_eq!(jsoup_text(p2), "Hello World & next");
        let button_doc = parse("<div><button>One</button>Two</div>");
        let button_div = button_doc
            .select(&Selector::parse("div").unwrap())
            .next()
            .unwrap();
        // jsoup 1.22.1 (Ksoup 0.2.6): TextBoundary separators were only added in 1.22.2.
        assert_eq!(jsoup_text(button_div), "OneTwo");
        let document3 = parse("<div><img src=x><input disabled><br><span>a</span><span>b</span></div>");
        let div3 = document3.select(&Selector::parse("div").unwrap()).next().unwrap();
        assert_eq!(
            pretty_inner_html(div3),
            "<img src=\"x\"><input disabled>\n<br>\n<span>a</span><span>b</span>"
        );
    }

    #[test]
    fn jsoup_selector_dialect_matches_reference_fixtures() {
        let document = parse(
            "<div><a href='/1'>One</a><a href='/2'>Two</a><a href='/3' data-x='foo bar'>Three</a><p>One two</p></div>",
        );
        let names = |selector: &str| -> Vec<String> {
            evaluate_selector(&document, None, selector)
                .unwrap()
                .into_iter()
                .filter_map(|id| document.tree.get(id))
                .filter_map(ElementRef::wrap)
                .map(jsoup_text)
                .collect()
        };
        assert_eq!(names("a:eq(1)"), vec!["Two"]);
        assert_eq!(names("a:lt(2)"), vec!["One", "Two"]);
        assert_eq!(names("a:gt(0)"), vec!["Two", "Three"]);
        assert_eq!(names("div:has(a)").len(), 1);
        assert_eq!(names("a:not(.x)").len(), 3);
        assert_eq!(names("a:contains(one)"), vec!["One"]);
        assert_eq!(names("a:containsOwn(two)"), vec!["Two"]);
        assert_eq!(names("a:matches(^T)"), vec!["Two", "Three"]);
        assert_eq!(names("a:matchesOwn(^T)"), vec!["Two", "Three"]);
        assert_eq!(names("[href~=^/\\d$]").len(), 3);
        assert_eq!(names("[^data-]").len(), 1);
        assert_eq!(names("[data-x~=(?i)FOO]").len(), 1);
        assert!(names(":matchText").is_empty());
        assert!(evaluate_selector(&document, None, "a:invalid(").is_none());
        let div = document.select(&Selector::parse("div").unwrap()).next().unwrap();
        let self_match = evaluate_selector(&document, Some(div), "div").unwrap();
        assert_eq!(self_match.len(), 1);
    }
}
