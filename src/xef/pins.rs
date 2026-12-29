//! Checks the pins and wires of FBD and LD blocks against the block definitions.
//!
//! Importing a file, Control Expert 15.1 drops a pin it does not know, with the
//! variable connected to it, and says nothing: Analyze still reports 0 errors.
//! When a wire ends on such a pin the whole section is lost. The file carries
//! the pins of every block type it uses, so both can be seen beforehand.

use super::model::{FbdBlock, ProjectDoc, SectionBody};
use crate::suggest::suggest_similar;
use std::collections::{BTreeMap, HashMap};

/// A pin or wire that Control Expert will not keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinProblem {
    /// Section or DFB part that holds the block.
    pub container: String,
    pub message: String,
    pub hint: String,
}

#[derive(Debug, Default)]
pub struct PinReport {
    pub problems: Vec<PinProblem>,
    /// Block types used without a definition in the file, and how many times.
    pub unchecked: BTreeMap<String, usize>,
}

/// Pins of one block type. Names are case-sensitive, as in Control Expert.
#[derive(Debug, Default)]
struct Signature<'a> {
    inputs: Vec<&'a str>,
    outputs: Vec<&'a str>,
    /// Inputs that can be repeated: prefix and first number (`IN`, 1 in `AND`; `IN`, 0 in `MUX`).
    series: Option<(&'a str, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Input,
    Output,
}

impl<'a> Signature<'a> {
    fn new(
        inputs: impl Iterator<Item = &'a str>,
        inouts: impl Iterator<Item = &'a str> + Clone,
        outputs: impl Iterator<Item = &'a str>,
        extensible: bool,
    ) -> Self {
        let inputs: Vec<&str> = inputs.collect();
        let series = inputs.last().filter(|_| extensible).and_then(|last| {
            let prefix = last.trim_end_matches(|c: char| c.is_ascii_digit());
            Some((prefix, last[prefix.len()..].parse().ok()?))
        });
        Self {
            inputs: inputs.into_iter().chain(inouts.clone()).collect(),
            outputs: outputs.chain(inouts).collect(),
            series,
        }
    }

    /// Last number of the series in a block with `extra` added pins. There are always two.
    fn last_in_series(&self, extra: u32) -> Option<(&'a str, u32, u32)> {
        let (prefix, first) = self.series?;
        Some((prefix, first, first.saturating_add(1).saturating_add(extra)))
    }

    fn names(&self, side: Side, extra: u32) -> Vec<String> {
        let fixed = match side {
            Side::Input => &self.inputs,
            Side::Output => &self.outputs,
        };
        let mut names: Vec<String> = fixed.iter().map(|n| (*n).to_owned()).collect();
        if side == Side::Input
            && let Some((prefix, first, last)) = self.last_in_series(extra.min(1000))
        {
            names.extend((first + 1..=last).map(|n| format!("{prefix}{n}")));
        }
        names.push(if side == Side::Input { "EN" } else { "ENO" }.to_owned());
        names
    }

    /// Why `pin` is not valid on `side`, or `None` when it is.
    fn explain(&self, pin: &str, side: Side, extra: u32) -> Option<String> {
        let names = self.names(side, extra);
        if names.iter().any(|n| n == pin) {
            return None;
        }
        if let Some(same) = names.iter().find(|n| n.eq_ignore_ascii_case(pin)) {
            return Some(format!("Pin names are case-sensitive: use `{same}`."));
        }
        let other = if side == Side::Input {
            Side::Output
        } else {
            Side::Input
        };
        if self.names(other, extra).iter().any(|n| n == pin) {
            let is = if other == Side::Input {
                "an input"
            } else {
                "an output"
            };
            return Some(format!("`{pin}` is {is} of this block."));
        }
        if side == Side::Input
            && let Some((prefix, first, last)) = self.last_in_series(extra)
            && let Some(number) = pin
                .strip_prefix(prefix)
                .and_then(|n| n.parse::<u32>().ok())
                .filter(|n| *n > last)
        {
            return Some(format!(
                "The block declares pins up to `{prefix}{last}`; set additionnalPinNumber=\"{}\" to use `{pin}`.",
                number - first - 1
            ));
        }
        let near = suggest_similar(pin, &names, 1);
        Some(match near.first() {
            Some(n) => format!("Did you mean `{n}`? Its pins are {}.", names.join(", ")),
            None => format!("Its pins are {}.", names.join(", ")),
        })
    }
}

/// Checks every block and wire of the sections, SFC parts and DFBs.
pub fn check_pins(doc: &ProjectDoc) -> PinReport {
    let mut signatures: HashMap<String, Signature> = HashMap::new();
    for b in &doc.library_blocks {
        signatures.insert(
            b.name.to_ascii_uppercase(),
            Signature::new(
                b.inputs.iter().map(String::as_str),
                b.inouts.iter().map(String::as_str),
                b.outputs.iter().map(String::as_str),
                b.extensible,
            ),
        );
    }
    for d in &doc.dfbs {
        signatures.insert(
            d.name.to_ascii_uppercase(),
            Signature::new(
                d.inputs.iter().map(|v| v.name.as_str()),
                d.inouts.iter().map(|v| v.name.as_str()),
                d.outputs.iter().map(|v| v.name.as_str()),
                false,
            ),
        );
    }
    let mut report = PinReport::default();
    for s in &doc.sections {
        check_body(
            &s.body,
            &format!("Section:{}", s.name),
            &signatures,
            &mut report,
        );
    }
    for d in &doc.dfbs {
        for s in &d.sections {
            let container = format!("DFB:{}.{}", d.name, s.name);
            check_body(&s.body, &container, &signatures, &mut report);
        }
    }
    report
}

fn label(block: &FbdBlock) -> String {
    match &block.instance_name {
        Some(name) => format!("{} `{name}`", block.type_name),
        None => block.type_name.clone(),
    }
}

fn check_body(
    body: &SectionBody,
    container: &str,
    signatures: &HashMap<String, Signature>,
    report: &mut PinReport,
) {
    let mut push = |message: String, hint: String| {
        report.problems.push(PinProblem {
            container: container.to_owned(),
            message,
            hint,
        });
    };
    let mut by_name: HashMap<&str, &FbdBlock> = HashMap::new();
    for block in &body.fbd_blocks {
        if let Some(name) = &block.instance_name {
            by_name.insert(name, block);
        }
        let Some(signature) = signatures.get(&block.type_name.to_ascii_uppercase()) else {
            *report.unchecked.entry(block.type_name.clone()).or_default() += 1;
            continue;
        };
        for (pins, side) in [(&block.inputs, Side::Input), (&block.outputs, Side::Output)] {
            for pin in pins {
                if let Some(hint) = signature.explain(&pin.formal, side, block.extra_pins) {
                    let lost = match &pin.effective {
                        Some(e) => format!(" and lose its connection to `{e}`"),
                        None => String::new(),
                    };
                    push(
                        format!(
                            "{} has no {} pin `{}`: Control Expert will drop it{lost}",
                            label(block),
                            if side == Side::Input {
                                "input"
                            } else {
                                "output"
                            },
                            pin.formal
                        ),
                        hint,
                    );
                }
            }
        }
    }
    for link in &body.fbd_links {
        for (object, pin, side) in [
            (&link.source_object, &link.source_pin, Side::Output),
            (&link.dest_object, &link.dest_pin, Side::Input),
        ] {
            // Control Expert finds a block with a wrong name by its position.
            let Some(block) = object.as_deref().and_then(|o| by_name.get(o)) else {
                continue;
            };
            if let Some(signature) = signatures.get(&block.type_name.to_ascii_uppercase())
                && let Some(hint) = signature.explain(pin, side, block.extra_pins)
            {
                push(
                    format!(
                        "A wire {} pin `{pin}` of {}, which has none: Control Expert will not be able to analyze or export the section",
                        if side == Side::Input {
                            "ends on input"
                        } else {
                            "starts at output"
                        },
                        label(block)
                    ),
                    hint,
                );
            }
        }
    }
    for part in &body.sfc_parts {
        let inner = format!("{container}/{}[{}]", part.kind, part.name);
        check_body(&part.body, &inner, signatures, report);
    }
}
