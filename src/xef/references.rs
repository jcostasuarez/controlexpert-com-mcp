//! The only list of places where an exchange file names a variable.
//!
//! Rename and delete walk the XML with [`places_in`]; cross-references and the
//! rename preview read the parsed model with [`uses_in_body`] and
//! [`uses_in_project`]. Those two match every [`Place`] without a wildcard, so
//! a place added to the table does not compile until both sides handle it.

use super::model::{ProjectDoc, SectionBody};

/// Where the text naming the variable is, relative to its element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Content,
    Attr(&'static str),
}

/// XML position of a place. `parent` narrows tags used for other things too.
pub struct Position {
    pub tags: &'static [&'static str],
    pub parent: Option<&'static str>,
    pub slot: Slot,
}

macro_rules! places {
    ($($(#[$doc:meta])* $name:ident: $tags:expr, $parent:expr, $slot:expr;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Place {
            $($(#[$doc])* $name,)+
        }
        impl Place {
            pub const ALL: &'static [Place] = &[$(Place::$name,)+];
            pub const fn position(self) -> Position {
                match self {
                    $(Place::$name => Position { tags: &$tags, parent: $parent, slot: $slot },)+
                }
            }
        }
    };
}

places! {
    StCode: ["STSource"], None, Slot::Content;
    IlCode: ["ILSource"], None, Slot::Content;
    FbdInstance: ["FFBBlock"], None, Slot::Attr("instanceName");
    /// Repeats the instance name of another block of the network.
    FbdExecAfter: ["FFBBlock"], None, Slot::Attr("execAfter");
    /// Repeats the instance name of a block of the network.
    FbdLinkEnd: ["linkSource", "linkDestination"], None, Slot::Attr("parentObjectName");
    FbdInput: ["inputVariable"], None, Slot::Attr("effectiveParameter");
    FbdOutput: ["outputVariable"], None, Slot::Attr("effectiveParameter");
    LdContact: ["contact"], None, Slot::Attr("contactVariableName");
    LdCoil: ["coil"], None, Slot::Attr("coilVariableName");
    /// Edge memory that Control Expert keeps next to a contact or coil.
    LdEdgeMemory: ["contact", "coil"], None, Slot::Attr("transVarName");
    LdCompare: ["expression"], None, Slot::Content;
    LdOperate: ["statement"], None, Slot::Content;
    SfcTransition: ["variableName"], Some("transitionCondition"), Slot::Content;
    SfcAction: ["variableName"], Some("actionName"), Slot::Content;
    SfcActionTime: ["tVariable"], None, Slot::Content;
    SfcStepTimes: ["varName"], Some("step"), Slot::Content;
    AnimationTable: ["elementDescription"], None, Slot::Attr("name");
    ScreenDisplay: ["varAnim"], None, Slot::Attr("name");
    ScreenCommand: ["varPilot"], None, Slot::Attr("name");
    ActivationCondition: ["sectionDesc", "SRDesc", "PouProgramDesc"], None, Slot::Attr("activationCondition");
    /// Variable mapped onto an element of a structure or array.
    ElementAlias: ["attribute"], Some("instanceElementDesc"), Slot::Attr("value");
    /// Variable that a hardware module creates for its Device DDT.
    ModuleDeviceDdt: ["deviceDDT"], None, Slot::Attr("implInstName");
}

impl Place {
    /// Ties the variable to a declaration or a module. It has to follow a
    /// rename and blocks a delete, but does not make the variable used.
    pub fn is_structural(self) -> bool {
        matches!(self, Place::ElementAlias | Place::ModuleDeviceDdt)
    }
}

/// Places of the variable names held directly by `node`.
pub fn places_in(node: roxmltree::Node<'_, '_>) -> impl Iterator<Item = (Place, Slot)> {
    let tag = node.tag_name().name().to_owned();
    let parent = node.parent().map(|p| p.tag_name().name().to_owned());
    let other_attribute = tag == "attribute"
        && !node
            .attribute("name")
            .is_some_and(|n| n.eq_ignore_ascii_case("Alias"));
    Place::ALL.iter().filter_map(move |&place| {
        let at = place.position();
        let here = at.tags.contains(&tag.as_str())
            && at.parent.is_none_or(|p| parent.as_deref() == Some(p))
            && !(place == Place::ElementAlias && other_attribute);
        here.then_some((place, at.slot))
    })
}

/// How to read the text of a [`Use`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    St,
    Il,
    /// A name, possibly with indexes: `first` is the role of the variable
    /// itself and `rest` the role of the variables used as indexes.
    Name {
        first: &'static str,
        rest: &'static str,
    },
}

const READ: Syntax = Syntax::Name {
    first: "read",
    rest: "read",
};
const WRITE: Syntax = Syntax::Name {
    first: "write",
    rest: "read",
};

/// Text of the model that names variables, found at `place`.
#[derive(Debug, Clone)]
pub struct Use<'a> {
    pub text: &'a str,
    pub syntax: Syntax,
    /// `None`: the full access path, when it says more than the variable.
    pub detail: Option<String>,
}

fn named<'a>(text: &'a str, syntax: Syntax, detail: String) -> Use<'a> {
    Use {
        text,
        syntax,
        detail: Some(detail),
    }
}

/// Uses at `place` in one section body, without its nested SFC parts.
/// `source` is the code when the body does not carry it.
pub fn uses_in_body<'a>(
    place: Place,
    body: &'a SectionBody,
    source: Option<&'a str>,
    language: &str,
) -> Vec<Use<'a>> {
    let code = |wanted: bool, syntax| {
        body.text
            .as_deref()
            .or(source)
            .filter(|_| wanted)
            .map(|text| Use {
                text,
                syntax,
                detail: None,
            })
            .into_iter()
            .collect()
    };
    let is_il = language.eq_ignore_ascii_case("IL");
    let ladder = |kind: &'static str, syntax: Syntax| {
        body.ld_elements
            .iter()
            .filter(|e| e.kind == kind)
            .filter_map(|e| match syntax {
                Syntax::Name { .. } => {
                    Some(named(e.variable.as_deref()?, syntax, e.subkind.clone()))
                }
                _ => Some(named(e.expression.as_deref()?, syntax, e.kind.clone())),
            })
            .collect()
    };
    match place {
        Place::StCode => code(!is_il, Syntax::St),
        Place::IlCode => code(is_il, Syntax::Il),
        Place::FbdInstance => body
            .fbd_blocks
            .iter()
            .filter_map(|b| {
                Some(named(
                    b.instance_name.as_deref()?,
                    Syntax::Name {
                        first: "call",
                        rest: "read",
                    },
                    format!("FFB {}", b.type_name),
                ))
            })
            .collect(),
        Place::FbdInput | Place::FbdOutput => body
            .fbd_blocks
            .iter()
            .flat_map(|b| {
                let (pins, syntax) = if place == Place::FbdInput {
                    (&b.inputs, READ)
                } else {
                    (&b.outputs, WRITE)
                };
                pins.iter().filter_map(move |pin| {
                    Some(named(
                        pin.effective.as_deref()?,
                        syntax,
                        format!("{}.{}", b.type_name, pin.formal),
                    ))
                })
            })
            .collect(),
        Place::LdContact => ladder("contact", READ),
        Place::LdCoil => ladder("coil", WRITE),
        Place::LdCompare => ladder("compare", Syntax::St),
        Place::LdOperate => ladder("operate", Syntax::St),
        Place::SfcTransition => body
            .sfc_transitions
            .iter()
            .enumerate()
            .filter(|(_, t)| t.kind == "variable")
            .filter_map(|(i, t)| {
                let not = if t.inverted { " (inverted)" } else { "" };
                Some(named(
                    t.condition.as_deref()?,
                    READ,
                    format!("transition#{i}{not}"),
                ))
            })
            .collect(),
        Place::SfcAction => body
            .sfc_actions
            .iter()
            .filter(|a| a.kind == "variable")
            .map(|a| {
                named(
                    &a.name,
                    WRITE,
                    format!("step {} action {}", a.step, a.qualifier),
                )
            })
            .collect(),
        Place::SfcActionTime => body
            .sfc_actions
            .iter()
            .filter_map(|a| {
                Some(named(
                    a.time.as_deref()?,
                    READ,
                    format!("step {} action {} time", a.step, a.qualifier),
                ))
            })
            .collect(),
        Place::SfcStepTimes => body
            .sfc_step_times
            .iter()
            .map(|t| named(&t.variable, READ, format!("step {} times", t.step)))
            .collect(),
        // They repeat a name that another place already reports.
        Place::FbdExecAfter | Place::FbdLinkEnd | Place::LdEdgeMemory => Vec::new(),
        // Outside the sections: see `uses_in_project`.
        Place::AnimationTable
        | Place::ScreenDisplay
        | Place::ScreenCommand
        | Place::ActivationCondition
        | Place::ElementAlias
        | Place::ModuleDeviceDdt => Vec::new(),
    }
}

/// Object outside the sections that holds a [`Use`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub kind: &'static str,
    pub name: String,
    pub task: Option<String>,
}

/// Uses at `place` outside the sections.
pub fn uses_in_project(place: Place, doc: &ProjectDoc) -> Vec<(Holder, Use<'_>)> {
    let holder = |kind, name: &str| Holder {
        kind,
        name: name.to_owned(),
        task: None,
    };
    match place {
        Place::AnimationTable => doc
            .animation_tables
            .iter()
            .flat_map(|t| {
                t.elements.iter().map(move |e| {
                    let text = Use {
                        text: &e.name,
                        syntax: Syntax::Name {
                            first: "anim_table",
                            rest: "anim_table",
                        },
                        detail: e.display_base.clone(),
                    };
                    (holder("anim_table", &t.name), text)
                })
            })
            .collect(),
        Place::ScreenDisplay | Place::ScreenCommand => {
            let (tag, first) = if place == Place::ScreenCommand {
                ("varPilot", "screen_pilot")
            } else {
                ("varAnim", "screen_anim")
            };
            let syntax = Syntax::Name {
                first,
                rest: "screen_anim",
            };
            let mut found = Vec::new();
            for screen in &doc.screens {
                for object in &screen.objects {
                    for link in object.links.iter().filter(|l| l.role == tag) {
                        found.push((
                            holder("screen", &screen.name),
                            named(
                                &link.name,
                                syntax,
                                format!("object#{} ({})", object.index, object.kind),
                            ),
                        ));
                    }
                }
            }
            found
        }
        Place::ActivationCondition => doc
            .tasks
            .iter()
            .flat_map(|t| {
                t.sections.iter().filter_map(move |s| {
                    let condition = s.activation_condition.as_deref()?;
                    let holder = Holder {
                        kind: "task",
                        name: format!("{}/{}", t.name, s.name),
                        task: Some(t.name.clone()),
                    };
                    let detail = format!("activationCondition: {condition}");
                    Some((holder, named(condition, READ, detail)))
                })
            })
            .collect(),
        Place::ElementAlias => doc
            .variables
            .iter()
            .flat_map(|v| {
                v.element_aliases.iter().map(move |(path, alias)| {
                    let dot = if path.starts_with('[') { "" } else { "." };
                    let syntax = Syntax::Name {
                        first: "alias",
                        rest: "alias",
                    };
                    let text = Use {
                        text: alias,
                        syntax,
                        detail: None,
                    };
                    (holder("variable", &format!("{}{dot}{path}", v.name)), text)
                })
            })
            .collect(),
        Place::ModuleDeviceDdt => doc
            .hardware
            .device_ddts
            .iter()
            .map(|name| {
                let syntax = Syntax::Name {
                    first: "device_ddt",
                    rest: "device_ddt",
                };
                let text = Use {
                    text: name,
                    syntax,
                    detail: None,
                };
                (holder("hardware", "Device DDT of a module"), text)
            })
            .collect(),
        // Inside the sections: see `uses_in_body`.
        Place::StCode
        | Place::IlCode
        | Place::FbdInstance
        | Place::FbdExecAfter
        | Place::FbdLinkEnd
        | Place::FbdInput
        | Place::FbdOutput
        | Place::LdContact
        | Place::LdCoil
        | Place::LdEdgeMemory
        | Place::LdCompare
        | Place::LdOperate
        | Place::SfcTransition
        | Place::SfcAction
        | Place::SfcActionTime
        | Place::SfcStepTimes => Vec::new(),
    }
}
