// SPDX-License-Identifier: GPL-2.0-or-later

//! A small XML tree for the 3MF and COLLADA readers. Both formats are
//! document-shaped and reference elements by id, so a tree is simpler than
//! event-driven state.

use crate::error::ConvertError;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

#[derive(Clone, Debug, Default)]
pub(crate) struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: String,
}

impl XmlNode {
    pub fn parse(bytes: &[u8], format: &'static str) -> Result<XmlNode, ConvertError> {
        let mut reader = Reader::from_reader(bytes);
        reader.config_mut().trim_text(true);
        let mut stack: Vec<XmlNode> = Vec::new();
        let mut root: Option<XmlNode> = None;
        loop {
            match reader.read_event() {
                Ok(Event::Start(element)) => stack.push(Self::from_start(&element)),
                Ok(Event::Empty(element)) => {
                    let node = Self::from_start(&element);
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else if root.is_none() {
                        root = Some(node);
                    }
                }
                Ok(Event::End(_)) => {
                    if let Some(node) = stack.pop() {
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(node);
                        } else if root.is_none() {
                            root = Some(node);
                        }
                    }
                }
                Ok(Event::Text(element)) => {
                    if let Some(current) = stack.last_mut() {
                        current.text.push_str(&element.xml10_content());
                    }
                }
                Ok(Event::CData(element)) => {
                    if let Some(current) = stack.last_mut() {
                        current.text.push_str(&element.into_inner());
                    }
                }
                Ok(Event::Eof) => break,
                Err(error) => {
                    return Err(ConvertError::Model(format!(
                        "could not read the {format} XML: {error}"
                    )));
                }
                _ => {}
            }
        }
        root.ok_or_else(|| {
            ConvertError::Model(format!("the {format} file contains no XML root element"))
        })
    }

    fn from_start(element: &BytesStart<'_>) -> XmlNode {
        let name = element.name().local_name().into_inner().to_owned();
        let attrs = element
            .attributes()
            .flatten()
            .map(|attribute| {
                let key = attribute.key.local_name().into_inner().to_owned();
                let value = attribute
                    .normalized_value(XmlVersion::Implicit1_0)
                    .map(|value| value.into_owned())
                    .unwrap_or_default();
                (key, value)
            })
            .collect();
        XmlNode {
            name,
            attrs,
            children: Vec::new(),
            text: String::new(),
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children.iter().filter(move |child| child.name == name)
    }

    pub fn text_trimmed(&self) -> &str {
        self.text.trim()
    }

    pub fn parse_f32s(&self) -> Vec<f32> {
        self.text_trimmed()
            .split_whitespace()
            .filter_map(|token| token.parse::<f32>().ok())
            .collect()
    }

    pub fn parse_f64s(&self) -> Vec<f64> {
        self.text_trimmed()
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect()
    }

    pub fn parse_i64s(&self) -> Vec<i64> {
        self.text_trimmed()
            .split_whitespace()
            .filter_map(|token| token.parse::<i64>().ok())
            .collect()
    }
}
