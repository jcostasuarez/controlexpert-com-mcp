//! Which ST code a project has and which names each piece can use.
//!
//! `ce_xef_validate` and `ce_xef_st_lint` both go through [`st_units`], so they
//! check the same code against the same names.

use super::model::{DfbDef, ProjectDoc, SectionBody, SfcPart};
use super::st_lint::{StLintResult, lint_st};
use std::collections::HashSet;
use std::rc::Rc;

/// Upper-case names visible to a piece of ST code.
#[derive(Debug, Clone, Default)]
pub struct StScope {
    /// `None` when the file declares no variables: nothing can be called undeclared.
    names: Option<HashSet<String>>,
    constants: HashSet<String>,
}

impl StScope {
    /// Names visible to the sections: variables, DFBs, sections and SFC steps.
    pub fn of_sections(doc: &ProjectDoc) -> Self {
        let constants = doc
            .variables
            .iter()
            .filter(|v| v.is_constant())
            .map(|v| v.name.to_ascii_uppercase())
            .collect();
        if doc.variables.is_empty() {
            return Self {
                names: None,
                constants,
            };
        }
        let mut names: HashSet<String> = doc
            .variables
            .iter()
            .map(|v| &v.name)
            .chain(doc.dfbs.iter().map(|d| &d.name))
            .chain(doc.library_blocks.iter().map(|b| &b.name))
            .chain(doc.sections.iter().map(|s| &s.name))
            .map(|n| n.to_ascii_uppercase())
            .collect();
        for s in &doc.sections {
            collect_sfc_steps(&s.body, &mut names);
        }
        Self {
            names: Some(names),
            constants,
        }
    }

    /// Names visible inside a DFB: only its own, and the DFB types.
    fn of_dfb(doc: &ProjectDoc, dfb: &DfbDef, global: &StScope) -> Self {
        let mut names: HashSet<String> = doc
            .dfbs
            .iter()
            .map(|d| &d.name)
            .chain(doc.library_blocks.iter().map(|b| &b.name))
            .map(|n| n.to_ascii_uppercase())
            .collect();
        let mut constants = HashSet::new();
        let own = dfb
            .inputs
            .iter()
            .chain(&dfb.inouts)
            .chain(&dfb.outputs)
            .chain(&dfb.public_vars)
            .chain(&dfb.private_vars)
            .map(|v| (v, false));
        for (v, external) in own.chain(dfb.external_vars.iter().map(|v| (v, true))) {
            let name = v.name.to_ascii_uppercase();
            if v.is_constant() || (external && global.constants.contains(&name)) {
                constants.insert(name.clone());
            }
            names.insert(name);
        }
        for sub in &dfb.sections {
            collect_sfc_steps(&sub.body, &mut names);
        }
        Self {
            names: Some(names),
            constants,
        }
    }

    fn with_name(&self, name: &str) -> Self {
        let mut scope = self.clone();
        if let Some(names) = &mut scope.names {
            names.insert(name.to_ascii_uppercase());
        }
        scope
    }

    pub fn lint(&self, code: &str) -> StLintResult {
        lint_st(code, self.names.as_ref(), Some(&self.constants))
    }
}

/// One piece of ST code of the project.
pub struct StUnit<'a> {
    /// `section` or `dfb`.
    pub kind: &'static str,
    /// Section or DFB that contains it.
    pub owner: &'a str,
    /// Full path, such as `Filling/action[Open]` or `Motor.Main`.
    pub container: String,
    pub task: Option<&'a str>,
    pub code: &'a str,
    scope: Rc<StScope>,
}

impl StUnit<'_> {
    pub fn lint(&self) -> StLintResult {
        self.scope.lint(self.code)
    }
}

/// Every piece of ST code: sections, SFC actions and transitions, and DFBs.
pub fn st_units(doc: &ProjectDoc) -> Vec<StUnit<'_>> {
    let mut units = Vec::new();
    let global = Rc::new(StScope::of_sections(doc));
    for sec in &doc.sections {
        let base = StUnit {
            kind: "section",
            owner: &sec.name,
            container: sec.name.clone(),
            task: sec.task.as_deref(),
            code: sec.body.text.as_deref().unwrap_or_default(),
            scope: global.clone(),
        };
        push_units(
            base,
            &sec.language,
            sec.body.text.is_some(),
            &sec.body,
            &mut units,
        );
    }
    for dfb in &doc.dfbs {
        let scope = Rc::new(StScope::of_dfb(doc, dfb, &global));
        for sub in &dfb.sections {
            let code = sub.source.as_deref().or(sub.body.text.as_deref());
            let base = StUnit {
                kind: "dfb",
                owner: &dfb.name,
                container: format!("{}.{}", dfb.name, sub.name),
                task: None,
                code: code.unwrap_or_default(),
                scope: scope.clone(),
            };
            push_units(base, &sub.language, code.is_some(), &sub.body, &mut units);
        }
    }
    units
}

fn push_units<'a>(
    base: StUnit<'a>,
    language: &str,
    has_code: bool,
    body: &'a SectionBody,
    units: &mut Vec<StUnit<'a>>,
) {
    push_sfc_parts(&base, &body.sfc_parts, units);
    if language == "ST" && has_code {
        units.push(base);
    }
}

fn push_sfc_parts<'a>(parent: &StUnit<'a>, parts: &'a [SfcPart], units: &mut Vec<StUnit<'a>>) {
    for part in parts {
        // A transition assigns its result to its own name (`Tr_1 := ...;`).
        let scope = if part.kind == "transition" && !part.name.is_empty() {
            Rc::new(parent.scope.with_name(&part.name))
        } else {
            parent.scope.clone()
        };
        let code = part.source.as_deref().or(part.body.text.as_deref());
        let base = StUnit {
            kind: parent.kind,
            owner: parent.owner,
            container: format!("{}/{}[{}]", parent.container, part.kind, part.name),
            task: parent.task,
            code: code.unwrap_or_default(),
            scope,
        };
        push_units(base, &part.language, code.is_some(), &part.body, units);
    }
}

/// Adds the names of the SFC steps of `body` and its nested parts.
pub(super) fn collect_sfc_steps(body: &SectionBody, names: &mut HashSet<String>) {
    names.extend(body.sfc_steps.iter().map(|s| s.to_ascii_uppercase()));
    for part in &body.sfc_parts {
        collect_sfc_steps(&part.body, names);
    }
}
