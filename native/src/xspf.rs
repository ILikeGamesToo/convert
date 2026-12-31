// SPDX-License-Identifier: GPL-2.0-or-later

//! XSPF playlists to JSPF, matching the website's xspf handler. The playlist
//! XML is read into a small namespace-aware tree so extension elements keep
//! their qualified names, attributes and mixed text in document order.

use crate::error::ConvertError;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::collections::HashMap;

const XSPF_NAMESPACE: &str = "http://xspf.org/ns/0/";
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone, Debug)]
enum Child {
    Element(Node),
    Text(String),
}

#[derive(Clone, Debug)]
struct Node {
    qname: String,
    local: String,
    namespace: Option<String>,
    attrs: Vec<(String, String)>,
    children: Vec<Child>,
    base: Option<String>,
}

impl Node {
    fn text_content(&self) -> String {
        let mut text = String::new();
        for child in &self.children {
            match child {
                Child::Element(node) => text.push_str(&node.text_content()),
                Child::Text(value) => text.push_str(value),
            }
        }
        text
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter_map(move |child| match child {
            Child::Element(node) if node.local == name && node.namespace == self.namespace => {
                Some(node)
            }
            _ => None,
        })
    }
}

fn xml_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Xml(message.into())
}

fn parse_xml(bytes: &[u8]) -> Result<Node, ConvertError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut scopes: Vec<HashMap<String, String>> = Vec::new();
    let mut bases: Vec<Option<String>> = Vec::new();
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                let scope = push_scope(&mut scopes, &element);
                let parent_base = bases.last().cloned().flatten();
                let node = node_from_start(&element, &scope, parent_base);
                let base = node.base.clone();
                stack.push(node);
                bases.push(base);
            }
            Ok(Event::Empty(element)) => {
                let scope = push_scope(&mut scopes, &element);
                let parent_base = bases.last().cloned().flatten();
                let node = node_from_start(&element, &scope, parent_base);
                scopes.pop();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Child::Element(node));
                } else if root.is_none() {
                    root = Some(node);
                }
            }
            Ok(Event::End(_)) => {
                let Some(node) = stack.pop() else {
                    return Err(xml_error("unexpected XML closing tag"));
                };
                scopes.pop();
                bases.pop();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Child::Element(node));
                } else if root.is_none() {
                    root = Some(node);
                }
            }
            Ok(Event::Text(element)) => {
                let raw = element.xml10_content();
                let text = quick_xml::escape::unescape(&raw)
                    .map_err(|error| xml_error(format!("could not decode XSPF text: {error}")))?
                    .into_owned();
                if let Some(current) = stack.last_mut() {
                    current.children.push(Child::Text(text));
                }
            }
            Ok(Event::CData(element)) => {
                let text = element.as_ref().to_owned();
                if let Some(current) = stack.last_mut() {
                    current.children.push(Child::Text(text));
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                let name = reference.as_ref();
                let text = if let Some(character) =
                    reference.resolve_char_ref().map_err(|error| {
                        xml_error(format!(
                            "could not decode XSPF character reference: {error}"
                        ))
                    })? {
                    character.to_string()
                } else if let Some(value) = quick_xml::escape::resolve_predefined_entity(name) {
                    value.to_owned()
                } else {
                    return Err(xml_error(format!("unknown XSPF entity &{name};")));
                };
                if let Some(current) = stack.last_mut() {
                    current.children.push(Child::Text(text));
                }
            }
            Ok(Event::Eof) => break,
            Err(error) => {
                return Err(xml_error(format!("could not read the XSPF XML: {error}")));
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(xml_error("the XSPF document has unclosed elements"));
    }
    root.ok_or_else(|| ConvertError::Niche {
        format: "XSPF",
        message: "Not an XSPF playlist: missing <playlist> root element.".to_owned(),
    })
}

fn push_scope(
    scopes: &mut Vec<HashMap<String, String>>,
    element: &BytesStart<'_>,
) -> HashMap<String, String> {
    let mut scope = scopes.last().cloned().unwrap_or_default();
    scope
        .entry("xml".to_owned())
        .or_insert_with(|| XML_NAMESPACE.to_owned());
    for attribute in element.attributes().flatten() {
        let name = attribute.key.as_ref().to_owned();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map(|value| value.into_owned())
            .unwrap_or_default();
        if name == "xmlns" {
            scope.insert(String::new(), value);
        } else if let Some(prefix) = name.strip_prefix("xmlns:") {
            scope.insert(prefix.to_owned(), value);
        }
    }
    scopes.push(scope.clone());
    scope
}

fn split_qname(qname: &str) -> (&str, &str) {
    match qname.split_once(':') {
        Some((prefix, local)) => (prefix, local),
        None => ("", qname),
    }
}

fn node_from_start(
    element: &BytesStart<'_>,
    scope: &HashMap<String, String>,
    parent_base: Option<String>,
) -> Node {
    let qname = element.name().as_ref().to_owned();
    let (prefix, local) = split_qname(&qname);
    let local = local.to_owned();
    let namespace = if prefix.is_empty() {
        scope.get("").cloned()
    } else {
        scope.get(prefix).cloned()
    };
    let attrs: Vec<(String, String)> = element
        .attributes()
        .flatten()
        .map(|attribute| {
            let key = attribute.key.as_ref().to_owned();
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
                .unwrap_or_default();
            (key, value)
        })
        .collect();
    let own_base = attrs.iter().find_map(|(key, value)| {
        let (attr_prefix, attr_local) = split_qname(key);
        if attr_local == "base"
            && (attr_prefix == "xml"
                || scope.get(attr_prefix).map(String::as_str) == Some(XML_NAMESPACE))
        {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        } else {
            None
        }
    });
    let base = match own_base {
        Some(base) => Some(resolve_uri(&base, parent_base.as_deref())),
        None => parent_base,
    };
    Node {
        qname,
        local,
        namespace,
        attrs,
        children: Vec::new(),
        base,
    }
}

fn has_scheme(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once(':') else {
        return false;
    };
    if scheme.is_empty() || !scheme.as_bytes()[0].is_ascii_alphabetic() {
        return false;
    }
    if !scheme
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
    {
        return false;
    }
    !rest.is_empty()
}

fn parse_base(base: &str) -> Option<(String, Option<String>, String, Option<String>)> {
    let colon = base.find(':')?;
    let scheme = &base[..colon];
    if scheme.is_empty() || !scheme.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let rest = &base[colon + 1..];
    let (authority, rest) = if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        (Some(after[..end].to_owned()), &after[end..])
    } else {
        (None, rest)
    };
    let rest = rest.split('#').next().unwrap_or(rest);
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path.to_owned(), Some(query.to_owned())),
        None => (rest.to_owned(), None),
    };
    Some((scheme.to_owned(), authority, path, query))
}

fn remove_dot_segments(path: &str) -> String {
    let mut output: Vec<&str> = Vec::new();
    let trailing_slash = path.ends_with('/');
    let segments: Vec<&str> = path.split('/').collect();
    let last = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        match *segment {
            "." => {
                if index == last && !trailing_slash {
                    output.push("");
                }
            }
            ".." => {
                if output.len() > 1 {
                    output.pop();
                }
                if index == last && !trailing_slash {
                    output.push("");
                }
            }
            other => output.push(other),
        }
    }
    let joined = output.join("/");
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// Resolves a URI reference against an absolute base, mirroring the website's
/// resolveUri: relative references are only resolved when both parse.
fn resolve_uri(uri: &str, base: Option<&str>) -> String {
    if uri.is_empty() || has_scheme(uri) {
        return uri.to_owned();
    }
    let Some(base) = base else {
        return uri.to_owned();
    };
    let Some((scheme, authority, base_path, base_query)) = parse_base(base) else {
        return uri.to_owned();
    };
    let mut reference = uri;
    let mut fragment = None;
    if let Some((before, after)) = reference.split_once('#') {
        reference = before;
        fragment = Some(after);
    }
    let mut query: Option<String> = None;
    if let Some((before, after)) = reference.split_once('?') {
        reference = before;
        query = Some(after.to_owned());
    }
    let mut resolved_authority = authority;
    let resolved_path;
    let resolved_query;
    if let Some(rest) = reference.strip_prefix("//") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        resolved_authority = Some(rest[..end].to_owned());
        let path_part = &rest[end..];
        let path_part = path_part.split(['?', '#']).next().unwrap_or(path_part);
        resolved_path = if path_part.is_empty() {
            base_path.clone()
        } else {
            remove_dot_segments(path_part)
        };
        resolved_query = query.or(base_query);
    } else if reference.is_empty() {
        resolved_path = base_path;
        resolved_query = query.or(base_query);
    } else if reference.starts_with('/') {
        resolved_path = remove_dot_segments(reference);
        resolved_query = query;
    } else {
        let directory = match base_path.rfind('/') {
            Some(position) => &base_path[..=position],
            None => "/",
        };
        resolved_path = remove_dot_segments(&format!("{directory}{reference}"));
        resolved_query = query;
    }
    let mut output = format!("{scheme}:");
    if let Some(authority) = resolved_authority {
        output.push_str("//");
        output.push_str(&authority);
    }
    output.push_str(&resolved_path);
    if let Some(query) = resolved_query {
        output.push('?');
        output.push_str(&query);
    }
    if let Some(fragment) = fragment {
        output.push('#');
        output.push_str(fragment);
    }
    output
}

fn uri_of(node: &Node) -> String {
    resolve_uri(node.text_content().trim(), node.base.as_deref())
}

fn read_text(parent: &Node, name: &str) -> Option<String> {
    parent.children_named(name).next().map(Node::text_content)
}

fn read_uri(parent: &Node, name: &str) -> Option<String> {
    parent.children_named(name).next().map(uri_of)
}

fn read_integer(parent: &Node, name: &str) -> Option<String> {
    let text = read_text(parent, name)?;
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix('+').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match digits.parse::<u64>() {
        Ok(value) => Some(value.to_string()),
        Err(_) => {
            let value = digits.parse::<f64>().ok()?;
            if value.is_finite() {
                Some(format!("{value}"))
            } else {
                None
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Json {
    Str(String),
    Num(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn object(entries: Vec<(&str, Option<Json>)>) -> Json {
        Json::Obj(
            entries
                .into_iter()
                .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
                .collect(),
        )
    }

    fn write(&self, output: &mut String, indent: usize) {
        match self {
            Json::Str(value) => {
                output
                    .push_str(&serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned()));
            }
            Json::Num(value) => output.push_str(value),
            Json::Arr(items) => {
                if items.is_empty() {
                    output.push_str("[]");
                    return;
                }
                output.push_str("[\n");
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        output.push_str(",\n");
                    }
                    output.push_str(&"  ".repeat(indent + 1));
                    item.write(output, indent + 1);
                }
                output.push('\n');
                output.push_str(&"  ".repeat(indent));
                output.push(']');
            }
            Json::Obj(entries) => {
                if entries.is_empty() {
                    output.push_str("{}");
                    return;
                }
                output.push_str("{\n");
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        output.push_str(",\n");
                    }
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(
                        &serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()),
                    );
                    output.push_str(": ");
                    value.write(output, indent + 1);
                }
                output.push('\n');
                output.push_str(&"  ".repeat(indent));
                output.push('}');
            }
        }
    }

    fn render(&self) -> String {
        let mut output = String::new();
        self.write(&mut output, 0);
        output
    }
}

fn read_uris(parent: &Node, name: &str) -> Option<Json> {
    let items: Vec<Json> = parent
        .children_named(name)
        .map(|node| Json::Str(uri_of(node)))
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(Json::Arr(items))
    }
}

fn read_links(parent: &Node) -> Option<Json> {
    let items: Vec<Json> = parent
        .children_named("link")
        .map(|link| {
            let rel = link.attr("rel").unwrap_or("").to_owned();
            Json::Obj(vec![(rel, Json::Str(uri_of(link)))])
        })
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(Json::Arr(items))
    }
}

fn read_meta(parent: &Node) -> Option<Json> {
    let items: Vec<Json> = parent
        .children_named("meta")
        .map(|meta| {
            let rel = meta.attr("rel").unwrap_or("").to_owned();
            Json::Obj(vec![(rel, Json::Str(meta.text_content()))])
        })
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(Json::Arr(items))
    }
}

fn read_attribution(playlist: &Node) -> Option<Json> {
    let attribution = playlist.children_named("attribution").next()?;
    let items: Vec<Json> = attribution
        .children
        .iter()
        .filter_map(|child| match child {
            Child::Element(node)
                if node.namespace == playlist.namespace
                    && matches!(node.local.as_str(), "location" | "identifier") =>
            {
                Some(Json::Obj(vec![(
                    node.local.clone(),
                    Json::Str(uri_of(node)),
                )]))
            }
            _ => None,
        })
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(Json::Arr(items))
    }
}

fn read_extension_body(element: &Node) -> Vec<Json> {
    let mut body = Vec::new();
    for child in &element.children {
        match child {
            Child::Element(node) => {
                let mut entries: Vec<(String, Json)> = node
                    .attrs
                    .iter()
                    .map(|(key, value)| (key.clone(), Json::Str(value.clone())))
                    .collect();
                entries.push(("_tag".to_owned(), Json::Str(node.qname.clone())));
                entries.push(("_children".to_owned(), Json::Arr(read_extension_body(node))));
                body.push(Json::Obj(entries));
            }
            Child::Text(text) => {
                if !text.trim().is_empty() {
                    body.push(Json::Str(text.clone()));
                }
            }
        }
    }
    body
}

fn read_extensions(parent: &Node) -> Option<Json> {
    let mut entries: Vec<(String, Vec<Json>)> = Vec::new();
    for extension in parent.children_named("extension") {
        let application = extension.attr("application").unwrap_or("").to_owned();
        let body = read_extension_body(extension);
        if let Some(existing) = entries.iter_mut().find(|(key, _)| *key == application) {
            existing.1.extend(body);
        } else {
            entries.push((application, body));
        }
    }
    if entries.is_empty() {
        None
    } else {
        Some(Json::Obj(
            entries
                .into_iter()
                .map(|(application, body)| (application, Json::Arr(body)))
                .collect(),
        ))
    }
}

fn read_track(track: &Node) -> Json {
    Json::object(vec![
        ("location", read_uris(track, "location")),
        ("identifier", read_uris(track, "identifier")),
        ("title", read_text(track, "title").map(Json::Str)),
        ("creator", read_text(track, "creator").map(Json::Str)),
        ("annotation", read_text(track, "annotation").map(Json::Str)),
        ("info", read_uri(track, "info").map(Json::Str)),
        ("image", read_uri(track, "image").map(Json::Str)),
        ("album", read_text(track, "album").map(Json::Str)),
        ("trackNum", read_integer(track, "trackNum").map(Json::Num)),
        ("duration", read_integer(track, "duration").map(Json::Num)),
        ("link", read_links(track)),
        ("meta", read_meta(track)),
        ("extension", read_extensions(track)),
    ])
}

pub(crate) fn xspf_to_jspf(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let root = parse_xml(input)?;
    if root.local != "playlist"
        || root.namespace.as_deref().unwrap_or(XSPF_NAMESPACE) != XSPF_NAMESPACE
    {
        return Err(ConvertError::Niche {
            format: "XSPF",
            message: "Not an XSPF playlist: missing <playlist> root element.".to_owned(),
        });
    }
    let tracks: Vec<Json> = root
        .children_named("trackList")
        .flat_map(|track_list| track_list.children_named("track"))
        .map(read_track)
        .collect();
    let playlist = Json::object(vec![
        ("title", read_text(&root, "title").map(Json::Str)),
        ("creator", read_text(&root, "creator").map(Json::Str)),
        ("annotation", read_text(&root, "annotation").map(Json::Str)),
        ("info", read_uri(&root, "info").map(Json::Str)),
        ("location", read_uri(&root, "location").map(Json::Str)),
        ("identifier", read_uri(&root, "identifier").map(Json::Str)),
        ("image", read_uri(&root, "image").map(Json::Str)),
        (
            "date",
            read_text(&root, "date").map(|date| Json::Str(date.trim().to_owned())),
        ),
        ("license", read_uri(&root, "license").map(Json::Str)),
        ("attribution", read_attribution(&root)),
        ("link", read_links(&root)),
        ("meta", read_meta(&root)),
        ("extension", read_extensions(&root)),
        ("track", Some(Json::Arr(tracks))),
    ]);
    let document = Json::Obj(vec![("playlist".to_owned(), playlist)]);
    Ok(document.render().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playlist(body: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">{body}</playlist>"
        )
    }

    fn convert(xml: &str) -> serde_json::Value {
        let bytes = xspf_to_jspf(xml.as_bytes()).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn converts_every_playlist_and_track_field() {
        let result = convert(&playlist(
            r#"
      <title>Mix</title>
      <creator>Jane</creator>
      <annotation>Notes</annotation>
      <info>http://example.com/info</info>
      <location>http://example.com/mix.xspf</location>
      <identifier>urn:mix</identifier>
      <image>http://example.com/mix.png</image>
      <date>2005-01-08T17:10:47-05:00</date>
      <license>http://example.com/license</license>
      <attribution>
        <identifier>urn:older</identifier>
        <location>http://example.com/old.xspf</location>
        <identifier>urn:oldest</identifier>
      </attribution>
      <link rel="http://example.com/rel">http://example.com/link</link>
      <meta rel="http://example.com/key">value</meta>
      <trackList>
        <track>
          <location>http://example.com/1.ogg</location>
          <location>http://example.com/1.mp3</location>
          <identifier>urn:track</identifier>
          <title>Song</title>
          <creator>Band</creator>
          <annotation>Good one</annotation>
          <info>http://example.com/song</info>
          <image>http://example.com/song.png</image>
          <album>Album</album>
          <trackNum>3</trackNum>
          <duration>185000</duration>
          <link rel="http://example.com/rel">http://example.com/a</link>
          <link rel="http://example.com/rel">http://example.com/b</link>
          <meta rel="http://example.com/key">track value</meta>
        </track>
      </trackList>"#,
        ));
        assert_eq!(
            result,
            serde_json::json!({
                "playlist": {
                    "title": "Mix",
                    "creator": "Jane",
                    "annotation": "Notes",
                    "info": "http://example.com/info",
                    "location": "http://example.com/mix.xspf",
                    "identifier": "urn:mix",
                    "image": "http://example.com/mix.png",
                    "date": "2005-01-08T17:10:47-05:00",
                    "license": "http://example.com/license",
                    "attribution": [
                        { "identifier": "urn:older" },
                        { "location": "http://example.com/old.xspf" },
                        { "identifier": "urn:oldest" }
                    ],
                    "link": [{ "http://example.com/rel": "http://example.com/link" }],
                    "meta": [{ "http://example.com/key": "value" }],
                    "track": [{
                        "location": ["http://example.com/1.ogg", "http://example.com/1.mp3"],
                        "identifier": ["urn:track"],
                        "title": "Song",
                        "creator": "Band",
                        "annotation": "Good one",
                        "info": "http://example.com/song",
                        "image": "http://example.com/song.png",
                        "album": "Album",
                        "trackNum": 3,
                        "duration": 185000,
                        "link": [
                            { "http://example.com/rel": "http://example.com/a" },
                            { "http://example.com/rel": "http://example.com/b" }
                        ],
                        "meta": [{ "http://example.com/key": "track value" }]
                    }]
                }
            })
        );
    }

    #[test]
    fn empty_track_list_becomes_an_empty_array_and_missing_fields_are_left_out() {
        assert_eq!(
            convert(&playlist("<trackList/>")),
            serde_json::json!({ "playlist": { "track": [] } })
        );
    }

    #[test]
    fn single_location_is_still_an_array_and_track_order_is_kept() {
        let result = convert(&playlist(
            r#"<trackList>
      <track><location>b.mp3</location></track>
      <track><location>a.mp3</location></track>
    </trackList>"#,
        ));
        assert_eq!(
            result["playlist"]["track"],
            serde_json::json!([
                { "location": ["b.mp3"] },
                { "location": ["a.mp3"] }
            ])
        );
    }

    #[test]
    fn unescapes_text_trims_uris_and_numbers_and_drops_invalid_numbers() {
        let result = convert(&playlist(
            r#"<title>Rock &amp; <![CDATA[<Roll>]]> é</title><trackList><track>
      <location>
        My%20Song.mp3?a=1&amp;b=2
      </location>
      <trackNum> 7 </trackNum>
      <duration>3:05</duration>
    </track></trackList>"#,
        ));
        assert_eq!(result["playlist"]["title"], "Rock & <Roll> é");
        assert_eq!(
            result["playlist"]["track"],
            serde_json::json!([{
                "location": ["My%20Song.mp3?a=1&b=2"],
                "trackNum": 7
            }])
        );
    }

    #[test]
    fn groups_extensions_by_application_and_keeps_their_xml() {
        let result = convert(&playlist(
            r#"
      <extension application="http://example.com/app">
        <app:item xmlns:app="http://example.com/ns" id="1">one<app:sub/></app:item>
      </extension>
      <extension application="http://example.com/app">two</extension>
      <trackList/>"#,
        ));
        assert_eq!(
            result["playlist"]["extension"],
            serde_json::json!({
                "http://example.com/app": [
                    {
                        "_tag": "app:item",
                        "xmlns:app": "http://example.com/ns",
                        "id": "1",
                        "_children": ["one", { "_tag": "app:sub", "_children": [] }]
                    },
                    "two"
                ]
            })
        );
    }

    #[test]
    fn handles_prefixed_and_missing_namespaces_and_ignores_foreign_elements() {
        let expected = serde_json::json!({
            "playlist": { "title": "Mix", "track": [{ "title": "Song" }] }
        });
        assert_eq!(
            convert(
                r#"<x:playlist version="1" xmlns:x="http://xspf.org/ns/0/" xmlns:o="urn:other">
      <o:title>Wrong</o:title><x:title>Mix</x:title>
      <x:trackList><x:track><x:title>Song</x:title></x:track></x:trackList>
    </x:playlist>"#
            ),
            expected
        );
        assert_eq!(
            convert(
                r#"<playlist version="1"><title>Mix</title>
      <trackList><track><title>Song</title></track></trackList></playlist>"#
            ),
            expected
        );
    }

    #[test]
    fn resolves_relative_uris_against_xml_base() {
        let result = convert(&playlist(
            r#"<trackList xml:base="http://example.com/music/"><track><location>song.mp3</location></track></trackList>"#,
        ));
        assert_eq!(
            result["playlist"]["track"][0]["location"],
            serde_json::json!(["http://example.com/music/song.mp3"])
        );
    }

    #[test]
    fn rejects_other_xml_and_malformed_files() {
        for xml in [
            "<html/>",
            r#"<playlist xmlns="urn:other"/>"#,
            "<playlist><title>Mix</playlist>",
            "not xml",
        ] {
            assert!(xspf_to_jspf(xml.as_bytes()).is_err(), "{xml}");
        }
    }
}
