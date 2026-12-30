//! `UsenetXml.kt`: a small XML reader for indexer answers, the same on every platform. It rejects
//! what Newznab never sends and a parser could be attacked with: document types and entity
//! declarations.

/// A node of an element: a child element or text.
#[derive(Debug, Clone, PartialEq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
}

/// `UsenetXmlElement`: names, attributes and text. Comments and processing instructions are dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct XmlElement {
    /// The name as written, prefix included, as in newznab:attr.
    pub qualified_name: String,
    attributes: Vec<(String, String)>,
    /// Child elements and text, in document order.
    pub nodes: Vec<XmlNode>,
}

impl XmlElement {
    pub fn local_name(&self) -> &str {
        self.qualified_name
            .split_once(':')
            .map_or(self.qualified_name.as_str(), |(_, local)| local)
    }

    /// The attribute's value, or "" when it is absent, as DOM's getAttribute.
    pub fn attribute(&self, name: &str) -> &str {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map_or("", |(_, value)| value.as_str())
    }

    /// The text of this element and of every element in it, as DOM's textContent.
    pub fn text_content(&self) -> String {
        let mut out = String::new();
        self.append_text(&mut out);
        out
    }

    fn append_text(&self, out: &mut String) {
        for node in &self.nodes {
            match node {
                XmlNode::Element(element) => element.append_text(out),
                XmlNode::Text(text) => out.push_str(text),
            }
        }
    }

    /// The elements in this one named `name` as written, in document order (getElementsByTagName).
    pub fn elements_named(&self, name: &str) -> Vec<&XmlElement> {
        self.descendants(&|element| element.qualified_name == name)
    }

    /// The elements in this one with local name `name` in any namespace
    /// (getElementsByTagNameNS("*", name)).
    pub fn elements_locally_named(&self, name: &str) -> Vec<&XmlElement> {
        self.descendants(&|element| element.local_name() == name)
    }

    fn descendants<'a>(&'a self, keep: &dyn Fn(&XmlElement) -> bool) -> Vec<&'a XmlElement> {
        let mut found = Vec::new();
        fn walk<'a>(
            element: &'a XmlElement,
            keep: &dyn Fn(&XmlElement) -> bool,
            found: &mut Vec<&'a XmlElement>,
        ) {
            for node in &element.nodes {
                if let XmlNode::Element(child) = node {
                    if keep(child) {
                        found.push(child);
                    }
                    walk(child, keep, found);
                }
            }
        }
        walk(self, keep, &mut found);
        found
    }
}

/// Why a document was refused (`IllegalArgumentException`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError(pub &'static str);

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for XmlError {}

fn require(condition: bool, message: &'static str) -> Result<(), XmlError> {
    if condition { Ok(()) } else { Err(XmlError(message)) }
}

/// `UsenetXml.parse`: errors for anything that is not well-formed.
pub fn parse(xml: &str) -> Result<XmlElement, XmlError> {
    Reader {
        text: xml,
        i: if xml.starts_with('\u{feff}') {
            '\u{feff}'.len_utf8()
        } else {
            0
        },
    }
    .document()
}

struct Reader<'a> {
    text: &'a str,
    i: usize,
}

/// Appends `node` to the innermost open element.
fn push_node(open: &mut [XmlElement], node: XmlNode) {
    if let Some(last) = open.last_mut() {
        last.nodes.push(node);
    }
}

impl Reader<'_> {
    fn rest(&self) -> &str {
        &self.text[self.i..]
    }

    fn find_from(&self, from: usize, needle: &str) -> Option<usize> {
        self.text.get(from..)?.find(needle).map(|at| at + from)
    }

    fn document(mut self) -> Result<XmlElement, XmlError> {
        let mut root: Option<XmlElement> = None;
        // The open elements; a closed one moves into its parent (or becomes the root).
        let mut open: Vec<XmlElement> = Vec::new();
        while self.i < self.text.len() {
            if !self.rest().starts_with('<') {
                let end = self.find_from(self.i, "<").unwrap_or(self.text.len());
                let chunk = decode(&self.text[self.i..end], false)?;
                if open.is_empty() {
                    require(chunk.trim().is_empty(), "Text outside the root element")?;
                } else {
                    push_node(&mut open, XmlNode::Text(chunk));
                }
                self.i = end;
                continue;
            }
            let rest = self.rest();
            if rest.starts_with("<?") {
                self.i = self.after("?>")?;
            } else if rest.starts_with("<!--") {
                self.i = self.after("-->")?;
            } else if rest.starts_with("<![CDATA[") {
                require(!open.is_empty(), "CDATA outside the root element")?;
                let end = self
                    .find_from(self.i + 9, "]]>")
                    .ok_or(XmlError("Unterminated CDATA section"))?;
                let data = self.text[self.i + 9..end]
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                push_node(&mut open, XmlNode::Text(data));
                self.i = end + 3;
            } else if rest.starts_with("<!") {
                return Err(XmlError("Document types are not accepted"));
            } else if rest.starts_with("</") {
                let end = self
                    .find_from(self.i, ">")
                    .ok_or(XmlError("Unterminated end tag"))?;
                let name = self.text[self.i + 2..end].trim();
                require(
                    open.last().is_some_and(|last| last.qualified_name == name),
                    "Mismatched end tag",
                )?;
                let closed = open.pop().expect("checked above");
                match open.last_mut() {
                    Some(parent) => parent.nodes.push(XmlNode::Element(closed)),
                    None => root = Some(closed),
                }
                self.i = end + 1;
            } else {
                let (element, empty) = self.start_tag()?;
                if open.is_empty() {
                    require(root.is_none(), "More than one root element")?;
                }
                if empty {
                    match open.last_mut() {
                        Some(parent) => parent.nodes.push(XmlNode::Element(element)),
                        None => root = Some(element),
                    }
                } else {
                    open.push(element);
                }
            }
        }
        require(open.is_empty(), "Unclosed element")?;
        root.ok_or(XmlError("No root element"))
    }

    fn after(&self, terminator: &str) -> Result<usize, XmlError> {
        let end = self
            .find_from(self.i, terminator)
            .ok_or(XmlError("Unterminated markup"))?;
        Ok(end + terminator.len())
    }

    fn start_tag(&mut self) -> Result<(XmlElement, bool), XmlError> {
        self.i += 1; // <
        let name = self.name()?;
        let mut attributes: Vec<(String, String)> = Vec::new();
        loop {
            self.skip_space();
            require(self.i < self.text.len(), "Unterminated start tag")?;
            let rest = self.rest();
            if rest.starts_with('>') {
                self.i += 1;
                return Ok((element(name, attributes), false));
            }
            if rest.starts_with("/>") {
                self.i += 2;
                return Ok((element(name, attributes), true));
            }
            let attribute = self.name()?;
            self.skip_space();
            require(self.rest().starts_with('='), "Attribute without a value")?;
            self.i += 1;
            self.skip_space();
            let quote = self.rest().chars().next();
            require(matches!(quote, Some('"' | '\'')), "Unquoted attribute value")?;
            let quote = quote.expect("checked above");
            let end = self
                .find_from(self.i + 1, &quote.to_string())
                .ok_or(XmlError("Unterminated attribute value"))?;
            require(
                self.find_from(self.i + 1, "<").is_none_or(|lt| lt > end),
                "Invalid attribute value",
            )?;
            let value = decode(&self.text[self.i + 1..end], true)?;
            // LinkedHashMap: a repeated attribute keeps its first place and its last value.
            match attributes.iter_mut().find(|(key, _)| *key == attribute) {
                Some(existing) => existing.1 = value,
                None => attributes.push((attribute, value)),
            }
            self.i = end + 1;
        }
    }

    fn name(&mut self) -> Result<String, XmlError> {
        let start = self.i;
        let length: usize = self
            .rest()
            .chars()
            .take_while(|c| !c.is_whitespace() && !"/>=<\"'".contains(*c))
            .map(char::len_utf8)
            .sum();
        self.i += length;
        require(self.i > start, "Missing name")?;
        Ok(self.text[start..self.i].to_owned())
    }

    fn skip_space(&mut self) {
        let length: usize = self
            .rest()
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum();
        self.i += length;
    }
}

fn element(name: String, attributes: Vec<(String, String)>) -> XmlElement {
    XmlElement {
        qualified_name: name,
        attributes,
        nodes: Vec::new(),
    }
}

/// `text` with its character and predefined entity references replaced. Written line breaks read
/// as one line feed, and in an `attribute` value as one space, as do written tabs; a referenced
/// line feed or tab (&#10;, &#9;) stays one.
fn decode(text: &str, attribute: bool) -> Result<String, XmlError> {
    if !text.contains('&')
        && !text.contains('\r')
        && !(attribute && (text.contains('\n') || text.contains('\t')))
    {
        return Ok(text.to_owned());
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if c == '\r' {
            out.push(if attribute { ' ' } else { '\n' });
            if matches!(chars.peek(), Some((_, '\n'))) {
                chars.next();
            }
            continue;
        }
        if c != '&' {
            out.push(if attribute && (c == '\n' || c == '\t') {
                ' '
            } else {
                c
            });
            continue;
        }
        let semicolon = text[index..]
            .find(';')
            .map(|at| at + index)
            .ok_or(XmlError("Unterminated entity reference"))?;
        let entity = &text[index + 1..semicolon];
        if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
            append_code_point(&mut out, kotlin_radix(hex, 16)?)?;
        } else if let Some(decimal) = entity.strip_prefix('#') {
            append_code_point(&mut out, kotlin_radix(decimal, 10)?)?;
        } else {
            out.push(match entity {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                _ => return Err(XmlError("Undefined entity")),
            });
        }
        while chars.peek().is_some_and(|(at, _)| *at <= semicolon) {
            chars.next();
        }
    }
    Ok(out)
}

/// Kotlin's `String.toInt(radix)`, which throws on anything else (a `NumberFormatException`, itself
/// an `IllegalArgumentException`).
fn kotlin_radix(digits: &str, radix: u32) -> Result<i64, XmlError> {
    i32::from_str_radix(digits, radix)
        .map(i64::from)
        .map_err(|_| XmlError("Invalid character reference"))
}

fn append_code_point(out: &mut String, code_point: i64) -> Result<(), XmlError> {
    require(
        (1..=0x10FFFF).contains(&code_point) && !(0xD800..=0xDFFF).contains(&code_point),
        "Invalid character reference",
    )?;
    out.push(char::from_u32(code_point as u32).ok_or(XmlError("Invalid character reference"))?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_newznab_answers() {
        let root = parse(
            "\u{feff}<?xml version=\"1.0\"?>\n<rss xmlns:newznab=\"x\"><!-- c --><channel><item>\
             <title>A &amp; B&#x2014;&#169;</title><newznab:attr name=\"size\" value=\"1\r\n2\"/>\
             <description><![CDATA[<b>x</b>\r\n]]></description></item></channel></rss>",
        )
        .unwrap();
        assert_eq!(root.qualified_name, "rss");
        let items = root.elements_named("item");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].elements_named("title")[0].text_content(), "A & B—©");
        let attr = root.elements_locally_named("attr");
        assert_eq!(attr[0].qualified_name, "newznab:attr");
        assert_eq!(attr[0].local_name(), "attr");
        assert_eq!(attr[0].attribute("value"), "1 2");
        assert_eq!(attr[0].attribute("missing"), "");
        assert_eq!(root.elements_named("description")[0].text_content(), "<b>x</b>\n");
    }

    #[test]
    fn refuses_what_newznab_never_sends() {
        assert_eq!(
            parse("<!DOCTYPE x [<!ENTITY a \"b\">]><x/>").unwrap_err().0,
            "Document types are not accepted"
        );
        assert_eq!(parse("<a>&ext;</a>").unwrap_err().0, "Undefined entity");
        assert_eq!(parse("<a></b>").unwrap_err().0, "Mismatched end tag");
        assert_eq!(parse("<a>").unwrap_err().0, "Unclosed element");
        assert_eq!(parse("<a/><b/>").unwrap_err().0, "More than one root element");
        assert_eq!(parse("x<a/>").unwrap_err().0, "Text outside the root element");
        assert_eq!(parse("<a b=c/>").unwrap_err().0, "Unquoted attribute value");
        assert_eq!(
            parse("<a>&#xD800;</a>").unwrap_err().0,
            "Invalid character reference"
        );
        assert_eq!(parse("").unwrap_err().0, "No root element");
        assert_eq!(
            parse("<a>&amp</a>").unwrap_err().0,
            "Unterminated entity reference"
        );
    }
}
