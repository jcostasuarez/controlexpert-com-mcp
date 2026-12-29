//! The only reader of `<IOScreen>`.
//!
//! [`ScreenContent`] keeps everything the file says, including what it does
//! not recognise, because replacing screens in Control Expert has to prove that
//! nothing is lost. [`screen_defs`] turns that into the [`ScreenDef`] used to
//! query and draw screens.

use super::model::{ScreenDef, ScreenObject, ScreenVarLink};
use super::parse::element_text;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// varAnim or varPilot.
    pub role: String,
    pub attrs: BTreeMap<String, String>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub object_id: String,
    pub description: String,
    pub links: Vec<Link>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub family: Option<String>,
    pub attrs: BTreeMap<String, String>,
    pub comment: Option<String>,
    pub objects: Vec<Object>,
}
impl Screen {
    pub fn name(&self) -> &str {
        self.attrs.get("name").map_or("", String::as_str)
    }
}
/// Everything inside `<IOScreen>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenContent {
    pub screens: Vec<Screen>,
    /// (name, FMId) of each family.
    pub families: Vec<(String, Option<String>)>,
    pub messages: Vec<BTreeMap<String, String>>,
    /// Paths of the elements this reader does not know.
    pub foreign: Vec<String>,
}

pub(crate) fn elements<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    node.children().filter(|c| c.is_element())
}

fn attrs(node: roxmltree::Node) -> BTreeMap<String, String> {
    node.attributes()
        .map(|a| (a.name().to_owned(), a.value().to_owned()))
        .collect()
}

impl ScreenContent {
    /// Adds the content of one `<IOScreen>` element.
    pub fn read(&mut self, node: roxmltree::Node) {
        for child in elements(node) {
            match child.tag_name().name() {
                "screen" => {
                    let s = screen(child, None, &mut self.foreign);
                    self.screens.push(s);
                }
                "family" => {
                    let name = child.attribute("name").unwrap_or_default();
                    self.families
                        .push((name.to_owned(), child.attribute("FMId").map(str::to_owned)));
                    for s in elements(child) {
                        if s.tag_name().name() == "screen" {
                            let parsed = screen(s, Some(name), &mut self.foreign);
                            self.screens.push(parsed);
                        } else {
                            self.foreign
                                .push(format!("IOScreen/family/{}", s.tag_name().name()));
                        }
                    }
                }
                "message" => self.messages.push(attrs(child)),
                other => self.foreign.push(format!("IOScreen/{other}")),
            }
        }
    }
}

/// Parses a `<screen>` element. Unknown child elements are recorded in
/// `foreign` instead of failing parse so future Control Expert schemas do not
/// break `ce_screens_export`, while `check_screens_only` still refuses to
/// overwrite content it cannot diff-verify.
fn screen(node: roxmltree::Node, family: Option<&str>, foreign: &mut Vec<String>) -> Screen {
    let mut s = Screen {
        family: family.map(str::to_owned),
        attrs: attrs(node),
        comment: None,
        objects: Vec::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => s.comment = element_text(child).or(Some(String::new())),
            "object" => s.objects.push(Object {
                object_id: child.attribute("objectID").unwrap_or_default().to_owned(),
                description: child
                    .attribute("description")
                    .unwrap_or_default()
                    .to_owned(),
                links: elements(child)
                    .map(|l| Link {
                        role: l.tag_name().name().to_owned(),
                        attrs: attrs(l),
                    })
                    .collect(),
            }),
            other => {
                foreign.push(format!("IOScreen/screen[{}]/{other}", s.name()));
            }
        }
    }
    s
}

/// Screens of one `<IOScreen>` element, decoded to query and draw them.
pub fn screen_defs(node: roxmltree::Node) -> Vec<ScreenDef> {
    let mut content = ScreenContent::default();
    content.read(node);
    content.screens.into_iter().map(ScreenDef::from).collect()
}

impl From<Screen> for ScreenDef {
    fn from(s: Screen) -> Self {
        let text = |name: &str| {
            s.attrs
                .get(name)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
        };
        ScreenDef {
            name: s.name().to_owned(),
            fm_id: text("FMId").map(str::to_owned),
            width: text("screenX").and_then(|v| v.parse().ok()),
            height: text("screenY").and_then(|v| v.parse().ok()),
            bk_color: text("BKColor").and_then(|v| v.parse().ok()),
            val_screen: text("valScreen").and_then(|v| v.parse().ok()),
            family: s.family,
            comment: s.comment.filter(|c| !c.is_empty()),
            objects: s
                .objects
                .into_iter()
                .enumerate()
                .map(|(index, o)| screen_object(index, o))
                .collect(),
        }
    }
}

fn screen_object(index: usize, object: Object) -> ScreenObject {
    let decoded = decode_screen_object_desc(&object.description);
    let kind = if object.description.trim_start().starts_with('(') {
        classify_bracketed_object_id(&object.object_id)
    } else {
        classify_screen_object_id(&object.object_id)
    };
    ScreenObject {
        index,
        kind: kind.to_owned(),
        object_id: object.object_id,
        description: object.description,
        x: decoded.x,
        y: decoded.y,
        width: decoded.width,
        height: decoded.height,
        texts: decoded.texts,
        links: object
            .links
            .into_iter()
            .filter(|l| matches!(l.role.as_str(), "varAnim" | "varPilot"))
            .map(|mut l| ScreenVarLink {
                name: l.attrs.remove("name").unwrap_or_default(),
                type_name: l.attrs.remove("typeName").unwrap_or_default(),
                description: l
                    .attrs
                    .remove("description")
                    .map(|d| d.trim().to_owned())
                    .filter(|d| !d.is_empty()),
                role: l.role,
            })
            .collect(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct DecodedScreenObject {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub texts: Vec<String>,
}

/// Decodes Control Expert `<object description="..."/>` proprietary string format.
/// Typically starts with integer coordinates (`x1 y1 x2 y2 ...`) and puts caption/texts between `|` separators.
///
/// Files written by Control Expert start with `(top,left,bottom,right)` instead, followed by
/// styles and `|caption|font|`.
pub fn decode_screen_object_desc(desc: &str) -> DecodedScreenObject {
    if let Some(found) = decode_bracketed_desc(desc) {
        return found;
    }
    let mut parts = desc.split('|');
    let head = parts.next().unwrap_or("");
    let nums: Vec<i32> = head
        .split_whitespace()
        .take(6)
        .filter_map(|t| t.parse::<i32>().ok())
        .collect();

    let (x, y, w, h) = if nums.len() >= 4 {
        // `x1 y1 x2 y2`: corner coordinates. Horizontal/vertical lines have a zero extent and
        // reversed corners are normalised; subtraction saturates to avoid overflow on corrupt input.
        let (x1, y1, x2, y2) = (nums[0], nums[1], nums[2], nums[3]);
        (
            Some(x1.min(x2)),
            Some(y1.min(y2)),
            Some(x2.saturating_sub(x1).saturating_abs()),
            Some(y2.saturating_sub(y1).saturating_abs()),
        )
    } else {
        (None, None, None, None)
    };

    let texts: Vec<String> = parts
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && !s
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '-' || c == ' ')
        })
        .map(str::to_owned)
        .collect();

    DecodedScreenObject {
        x,
        y,
        width: w,
        height: h,
        texts,
    }
}

fn decode_bracketed_desc(desc: &str) -> Option<DecodedScreenObject> {
    let (rect, rest) = desc.trim_start().strip_prefix('(')?.split_once(')')?;
    let nums: Vec<i32> = rect
        .split(',')
        .map(|t| t.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [top, left, bottom, right] = nums[..] else {
        return None;
    };
    let caption = rest.split('|').nth(1).map(str::trim).unwrap_or_default();
    Some(DecodedScreenObject {
        x: Some(left.min(right)),
        y: Some(top.min(bottom)),
        width: Some(right.saturating_sub(left).saturating_abs()),
        height: Some(bottom.saturating_sub(top).saturating_abs()),
        texts: if caption.is_empty() {
            Vec::new()
        } else {
            vec![caption.to_owned()]
        },
    })
}

/// Object numbers seen in files written by Control Expert 15.1; the rest are
/// reported as `widget`.
fn classify_bracketed_object_id(id: &str) -> &'static str {
    match id {
        "10" => "line",
        "11" => "rectangle",
        "12" => "ellipse",
        "14" => "polygon",
        "15" => "text",
        "18" => "button",
        _ => "widget",
    }
}

fn classify_screen_object_id(id: &str) -> &'static str {
    match id {
        "0" => "line",
        "1" => "rectangle",
        "2" => "rounded_rectangle",
        "3" => "ellipse",
        "4" => "polygon",
        "5" => "polyline",
        "6" => "arc",
        "7" => "text",
        "8" => "bitmap",
        "9" => "button",
        "10" => "numeric_display",
        "11" => "bargraph",
        "12" => "trend",
        "13" => "message_list",
        "14" => "group",
        "15" => "lamp",
        _ => "widget",
    }
}
