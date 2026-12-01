//! Pure-Rust parser for Control Expert `.XEF`, `.ZEF`, `.XFM`, `.XSY`, `.XVM`, `.XDD`, `.XDB`, `.XST`, `.XBD`, `.XLD`, `.XTB`.

use super::model::*;
use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// Raw loaded exchange file (XML text plus optional `.ZEF` archive metadata).
#[derive(Debug, Clone)]
pub struct LoadedXml {
    pub xml: String,
    pub from_zef: bool,
    pub zef_xml_entry: Option<String>,
    pub zef_extra_entries: Vec<String>,
}

/// Loads raw XML text from `.XEF`/`.XFM`/`.XSY`/etc. or extracts the inner `.xef` from a `.ZEF` ZIP archive.
pub fn load_xml_from_path(path: &Path) -> Result<LoadedXml> {
    if !path.is_file() {
        return Err(Error::new(
            "file_error",
            format!("File does not exist: {}", path.display()),
        ));
    }
    let bytes = std::fs::read(path).map_err(|e| {
        Error::new(
            "file_error",
            format!("Could not read {}: {e}", path.display()),
        )
    })?;

    // ZIP magic bytes: PK\x03\x04 (covers .ZEF and any zipped Control Expert archive).
    let is_zip = bytes.len() >= 4 && bytes[0] == 0x50 && bytes[1] == 0x4B;
    if is_zip
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zef"))
    {
        return extract_from_zef(&bytes, path);
    }

    let xml = decode_xml_bytes(&bytes)?;
    Ok(LoadedXml {
        xml,
        from_zef: false,
        zef_xml_entry: None,
        zef_extra_entries: Vec::new(),
    })
}

fn extract_from_zef(bytes: &[u8], path: &Path) -> Result<LoadedXml> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| {
        Error::new(
            "invalid_xef",
            format!("Could not open .ZEF archive {}: {e}", path.display()),
        )
    })?;

    let mut xml_entry_name: Option<String> = None;
    let mut extra_entries = Vec::new();

    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| {
            Error::new(
                "invalid_xef",
                format!("Corrupt .ZEF entry #{i} in {}: {e}", path.display()),
            )
        })?;
        let name = entry.name().to_owned();
        if xml_entry_name.is_none()
            && (name.to_ascii_lowercase().ends_with(".xef")
                || name.eq_ignore_ascii_case("unitpro.xef"))
        {
            xml_entry_name = Some(name);
        } else {
            extra_entries.push(name);
        }
    }

    let Some(xml_name) = xml_entry_name else {
        return Err(Error::new(
            "invalid_xef",
            format!("No .xef entry found inside .ZEF archive {}", path.display()),
        ));
    };

    let mut entry = archive.by_name(&xml_name).map_err(|e| {
        Error::new(
            "invalid_xef",
            format!("Could not read {xml_name} from {}: {e}", path.display()),
        )
    })?;
    let mut xml_bytes = Vec::new();
    entry.read_to_end(&mut xml_bytes).map_err(|e| {
        Error::new(
            "invalid_xef",
            format!("Failed reading {xml_name} from {}: {e}", path.display()),
        )
    })?;

    let xml = decode_xml_bytes(&xml_bytes)?;
    Ok(LoadedXml {
        xml,
        from_zef: true,
        zef_xml_entry: Some(xml_name),
        zef_extra_entries: extra_entries,
    })
}

/// Decodes UTF-8 (with optional BOM), UTF-16LE/BE (with BOM), or Windows-1252 fallback.
pub fn decode_xml_bytes(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Ok(String::from_utf8_lossy(&bytes[3..]).into_owned());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Ok(String::from_utf16_lossy(&u16s));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return Ok(String::from_utf16_lossy(&u16s));
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok(s.to_owned()),
        Err(_) => {
            // Latin-1 / Windows-1252 lossless byte-to-char fallback (common in older Unity Pro exports)
            Ok(bytes.iter().map(|&b| b as char).collect())
        }
    }
}

pub fn parse_file(path: &Path) -> Result<ProjectDoc> {
    let loaded = load_xml_from_path(path)?;
    let mut doc = parse_xml(&loaded.xml)?;
    doc.header.from_zef = loaded.from_zef;
    doc.header.zef_xml_entry = loaded.zef_xml_entry;
    doc.header.zef_extra_entries = loaded.zef_extra_entries;
    Ok(doc)
}

pub fn parse_xml(raw_xml: &str) -> Result<ProjectDoc> {
    let text = raw_xml.strip_prefix('\u{feff}').unwrap_or(raw_xml);
    let xml_doc = roxmltree::Document::parse(text)
        .map_err(|e| Error::new("invalid_xef", format!("XML parse error: {e}")))?;
    let root = xml_doc.root_element();
    let root_tag = root.tag_name().name().to_owned();

    let kind = match root_tag.as_str() {
        "FEFExchangeFile" => ExchangeKind::Application,
        "FMExchangeFile" => ExchangeKind::FunctionalModule,
        "VariablesExchangeFile" => ExchangeKind::Variables,
        "XVMExchangeFile" => ExchangeKind::VariableMapping,
        "DDTExchangeFile" => ExchangeKind::Ddt,
        "FBExchangeFile" => ExchangeKind::Dfb,
        "STExchangeFile"
        | "FBDExchangeFile"
        | "LDExchangeFile"
        | "ILExchangeFile"
        | "SFCExchangeFile"
        | "PGMExchangeFile"
        | "PRSExchangeFile"
        | "PUExchangeFile"
        | "LL984NetworkExchangeFile"
        | "LL984SegmentExchangeFile" => ExchangeKind::Program,
        "TABExchangeFile" => ExchangeKind::AnimationTable,
        "SCRExchangeFile" => ExchangeKind::Screens,
        "COMExchangeFile" => ExchangeKind::Communications,
        "IOExchangeFile" => ExchangeKind::IoConf,
        _ => ExchangeKind::Other,
    };

    let mut proj = ProjectDoc {
        kind,
        header: HeaderInfo {
            root_tag,
            ..Default::default()
        },
        hardware: HardwareInfo::default(),
        variables: Vec::new(),
        ddts: Vec::new(),
        dfbs: Vec::new(),
        tasks: Vec::new(),
        sections: Vec::new(),
        functional_modules: Vec::new(),
        animation_tables: Vec::new(),
        screens: Vec::new(),
        settings: BTreeMap::new(),
        raw_xml: text.to_owned(),
    };

    for child in elements(root) {
        match child.tag_name().name() {
            "fileHeader" => {
                proj.header.company = opt_attr(child, "company");
                proj.header.product = opt_attr(child, "product");
                proj.header.content = opt_attr(child, "content");
                proj.header.file_date_time = opt_attr(child, "dateTime");
            }
            "contentHeader" => {
                proj.header.project_name = opt_attr(child, "name");
                proj.header.project_version = opt_attr(child, "version");
                proj.header.project_date_time = opt_attr(child, "dateTime");
                proj.header.comment = child_text(child, "comment");
            }
            "commParameters" => {
                proj.hardware.comm_driver = opt_attr(child, "driver")
                    .or_else(|| opt_attr(child, "media"))
                    .or_else(|| opt_attr(child, "PLCAddress"));
                proj.hardware.comm_address =
                    opt_attr(child, "PLCAddress").or_else(|| opt_attr(child, "address"));
                // Also inspect nested PLCAddress / simulatorAddress elements
                for sub in elements(child) {
                    if sub.tag_name().name() == "PLCAddress" {
                        if let Some(a) = opt_attr(sub, "address") {
                            proj.hardware.comm_address = Some(a);
                        }
                        if let Some(m) = opt_attr(sub, "media") {
                            proj.hardware.comm_driver = Some(m);
                        }
                    }
                }
            }
            "IOConf" => parse_io_conf(child, &mut proj.hardware),
            "comm" => parse_comm(child, &mut proj.hardware),
            "logicConf" => parse_logic_conf(child, &mut proj),
            "dataBlock" => {
                for v in elements(child) {
                    if v.tag_name().name() == "variables" {
                        proj.variables.push(parse_variable(v));
                    }
                }
            }
            "DDTSource" => proj.ddts.push(parse_ddt(child)),
            "FBSource" => proj.dfbs.push(parse_dfb(child)),
            "program" => proj.sections.push(parse_program(child)),
            "SFCProgram" => proj.sections.push(parse_sfc_program(child)),
            "LL984Program" => proj.sections.push(parse_ll984_program(child)),
            "animationTable" => proj.animation_tables.push(parse_anim_table(child)),
            "IOScreen" => parse_io_screen(child, &mut proj.screens),
            "settings" => parse_settings(child, &mut proj.settings),
            _ => {}
        }
    }

    Ok(proj)
}

fn elements<'a, 'i>(
    node: roxmltree::Node<'a, 'i>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    node.children().filter(|c| c.is_element())
}

fn opt_attr(node: roxmltree::Node, name: &str) -> Option<String> {
    node.attribute(name)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn child_text(node: roxmltree::Node, tag: &str) -> Option<String> {
    elements(node)
        .find(|c| c.tag_name().name() == tag)
        .and_then(|c| c.text())
        .map(|s| s.to_owned())
}

fn parse_variable(node: roxmltree::Node) -> Variable {
    let mut var = Variable {
        name: node.attribute("name").unwrap_or_default().to_owned(),
        type_name: node.attribute("typeName").unwrap_or_default().to_owned(),
        topological_address: opt_attr(node, "topologicalAddress"),
        comment: None,
        initial_value: None,
        attributes: BTreeMap::new(),
        element_inits: BTreeMap::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => var.comment = Some(child.text().unwrap_or_default().to_owned()),
            "attribute" => {
                if let (Some(k), Some(v)) = (child.attribute("name"), child.attribute("value")) {
                    var.attributes.insert(k.to_owned(), v.to_owned());
                }
            }
            "variableInit" => {
                var.initial_value = child.attribute("value").map(str::to_owned);
            }
            "instanceElementDesc" => {
                collect_instance_inits(child, "", &mut var.element_inits);
            }
            _ => {}
        }
    }
    var
}

fn collect_instance_inits(node: roxmltree::Node, prefix: &str, out: &mut BTreeMap<String, String>) {
    let name = node.attribute("name").unwrap_or_default();
    let full = if prefix.is_empty() {
        name.to_owned()
    } else if name.starts_with('[') {
        format!("{prefix}{name}")
    } else {
        format!("{prefix}.{name}")
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "value" => {
                if let Some(t) = child.text() {
                    out.insert(full.clone(), t.to_owned());
                }
            }
            "instanceElementDesc" => collect_instance_inits(child, &full, out),
            _ => {}
        }
    }
}

fn parse_ddt(node: roxmltree::Node) -> DdtDef {
    let mut ddt = DdtDef {
        name: node.attribute("DDTName").unwrap_or_default().to_owned(),
        version: opt_attr(node, "version"),
        date_time: opt_attr(node, "dateTime"),
        comment: None,
        array_def: None,
        fields: Vec::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => ddt.comment = Some(child.text().unwrap_or_default().to_owned()),
            "array" => ddt.array_def = child.text().map(|s| s.trim().to_owned()),
            "structure" => {
                for v in elements(child) {
                    if v.tag_name().name() == "variables" {
                        ddt.fields.push(parse_variable(v));
                    }
                }
            }
            _ => {}
        }
    }
    ddt
}

fn parse_dfb(node: roxmltree::Node) -> DfbDef {
    let mut dfb = DfbDef {
        name: node
            .attribute("nameOfFBType")
            .unwrap_or_default()
            .to_owned(),
        version: opt_attr(node, "version"),
        date_time: opt_attr(node, "dateTime"),
        comment: None,
        encrypted: false,
        inputs: Vec::new(),
        inouts: Vec::new(),
        outputs: Vec::new(),
        public_vars: Vec::new(),
        private_vars: Vec::new(),
        external_vars: Vec::new(),
        sections: Vec::new(),
    };

    let collect_vars = |container: roxmltree::Node, dest: &mut Vec<Variable>| {
        for v in elements(container) {
            if v.tag_name().name() == "variables" {
                dest.push(parse_variable(v));
            }
        }
    };

    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => dfb.comment = Some(child.text().unwrap_or_default().to_owned()),
            "crypted" => dfb.encrypted = true,
            "inputParameters" => collect_vars(child, &mut dfb.inputs),
            "inOutParameters" => collect_vars(child, &mut dfb.inouts),
            "outputParameters" => collect_vars(child, &mut dfb.outputs),
            "publicLocalVariables" => collect_vars(child, &mut dfb.public_vars),
            "privateLocalVariables" => collect_vars(child, &mut dfb.private_vars),
            "externalVariables" => collect_vars(child, &mut dfb.external_vars),
            "ExternalToolsOnly" => {
                for sub in elements(child) {
                    match sub.tag_name().name() {
                        "inputParameters" => collect_vars(sub, &mut dfb.inputs),
                        "inOutParameters" => collect_vars(sub, &mut dfb.inouts),
                        "outputParameters" => collect_vars(sub, &mut dfb.outputs),
                        "publicLocalVariables" => collect_vars(sub, &mut dfb.public_vars),
                        _ => {}
                    }
                }
            }
            "FBProgram" => {
                let sec_name = child.attribute("name").unwrap_or(&dfb.name).to_owned();
                let comment = child_text(child, "comment");
                let (language, body) = parse_section_body(child);
                let source = body.text.clone();
                dfb.sections.push(DfbSection {
                    name: sec_name,
                    language,
                    comment,
                    source,
                    body,
                });
            }
            _ => {}
        }
    }
    dfb
}

fn parse_logic_conf(node: roxmltree::Node, proj: &mut ProjectDoc) {
    for res in elements(node) {
        if res.tag_name().name() != "resource" {
            continue;
        }
        if proj.hardware.resource_name.is_none() {
            proj.hardware.resource_name = opt_attr(res, "resName");
        }
        if proj.hardware.resource_ident.is_none() {
            proj.hardware.resource_ident = opt_attr(res, "resIdent");
        }
        for child in elements(res) {
            match child.tag_name().name() {
                "taskDesc" => {
                    let mut task = TaskDef {
                        name: child.attribute("task").unwrap_or_default().to_owned(),
                        task_type: child.attribute("taskType").unwrap_or_default().to_owned(),
                        period_ms: child
                            .attribute("valueType")
                            .and_then(|v| v.parse::<u32>().ok()),
                        watchdog_ms: child
                            .attribute("maxExecTime")
                            .and_then(|v| v.parse::<u32>().ok()),
                        comment: child_text(child, "comment"),
                        sections: Vec::new(),
                    };
                    for sec in elements(child) {
                        match sec.tag_name().name() {
                            "sectionDesc" | "PouProgramDesc" | "SRDesc" => {
                                task.sections.push(TaskSectionRef {
                                    name: sec.attribute("name").unwrap_or_default().to_owned(),
                                    kind: match sec.tag_name().name() {
                                        "SRDesc" => "SR".to_owned(),
                                        "PouProgramDesc" => "POU".to_owned(),
                                        _ => "section".to_owned(),
                                    },
                                    activation_condition: opt_attr(sec, "activationCondition"),
                                    logic_condition: opt_attr(sec, "logicCondition"),
                                    fm_name: opt_attr(sec, "FMName"),
                                    fm_id: opt_attr(sec, "FMId"),
                                });
                            }
                            _ => {}
                        }
                    }
                    proj.tasks.push(task);
                }
                "FMDesc" => parse_fm_desc(child, None, &mut proj.functional_modules),
                _ => {}
            }
        }
    }
}

fn parse_fm_desc(node: roxmltree::Node, parent: Option<&str>, out: &mut Vec<FmNode>) {
    let name = node.attribute("name").unwrap_or_default();
    let fm_id = node.attribute("FMId").unwrap_or_default();
    let next_parent = if fm_id == "ROOT" {
        parent
    } else {
        out.push(FmNode {
            name: name.to_owned(),
            fm_id: fm_id.to_owned(),
            parent: parent.map(str::to_owned),
            comment: opt_attr(node, "comment").or_else(|| child_text(node, "comment")),
        });
        Some(name)
    };
    for child in elements(node) {
        if child.tag_name().name() == "FMDesc" {
            parse_fm_desc(child, next_parent, out);
        }
    }
}

fn parse_program(node: roxmltree::Node) -> SectionDef {
    let mut sec = SectionDef::default();
    if let Some(ident) = elements(node).find(|c| c.tag_name().name() == "identProgram") {
        sec.name = ident.attribute("name").unwrap_or_default().to_owned();
        sec.kind = ident.attribute("type").unwrap_or("section").to_owned();
        sec.task = opt_attr(ident, "task");
        sec.fm_id = opt_attr(ident, "FMId");
        sec.protection = opt_attr(ident, "protectionInfo");
        sec.comment = child_text(ident, "comment");
    }
    let (language, body) = parse_section_body(node);
    sec.language = language;
    sec.body = body;
    sec
}

fn parse_sfc_program(node: roxmltree::Node) -> SectionDef {
    let mut sec = SectionDef {
        language: "SFC".to_owned(),
        ..Default::default()
    };
    if let Some(ident) = elements(node).find(|c| c.tag_name().name() == "identProgram") {
        sec.name = ident.attribute("name").unwrap_or_default().to_owned();
        sec.kind = ident.attribute("type").unwrap_or("section").to_owned();
        sec.task = opt_attr(ident, "task");
        sec.fm_id = opt_attr(ident, "FMId");
        sec.protection = opt_attr(ident, "protectionInfo");
        sec.comment = child_text(ident, "comment");
    }
    for child in elements(node) {
        match child.tag_name().name() {
            "crypted" => sec.body.encrypted = true,
            "chartSource" | "macroSource" => {
                for desc in child.descendants().filter(|n| n.is_element()) {
                    if desc.tag_name().name() == "step"
                        && let Some(step_name) = opt_attr(desc, "stepName")
                    {
                        sec.body.sfc_steps.push(step_name);
                    }
                }
            }
            "actionSource" | "transitionSource" => {
                let kind = if child.tag_name().name() == "actionSource" {
                    "action"
                } else {
                    "transition"
                };
                let name = child.attribute("name").unwrap_or_default().to_owned();
                let (lang, body) = parse_section_body(child);
                let source = body.text.clone();
                sec.body.sfc_parts.push(SfcPart {
                    kind: kind.to_owned(),
                    name,
                    language: lang,
                    source,
                    body,
                });
            }
            _ => {}
        }
    }
    sec
}

fn parse_ll984_program(node: roxmltree::Node) -> SectionDef {
    let mut sec = SectionDef {
        language: "LL984".to_owned(),
        ..Default::default()
    };
    if let Some(ident) = elements(node).find(|c| c.tag_name().name() == "identProgram") {
        sec.name = ident.attribute("name").unwrap_or_default().to_owned();
        sec.kind = ident.attribute("type").unwrap_or("section").to_owned();
        sec.task = opt_attr(ident, "task");
        sec.fm_id = opt_attr(ident, "FMId");
        sec.comment = child_text(ident, "comment");
    }
    for child in elements(node) {
        match child.tag_name().name() {
            "crypted" => sec.body.encrypted = true,
            "LL984Network" => sec.body.rung_count += 1,
            _ => {}
        }
    }
    sec
}

fn parse_section_body(container: roxmltree::Node) -> (String, SectionBody) {
    let mut body = SectionBody::default();
    for child in elements(container) {
        match child.tag_name().name() {
            "STSource" => {
                body.text = Some(child.text().unwrap_or_default().to_owned());
                return ("ST".to_owned(), body);
            }
            "ILSource" => {
                body.text = Some(child.text().unwrap_or_default().to_owned());
                return ("IL".to_owned(), body);
            }
            "FBDSource" => {
                parse_fbd_source(child, &mut body);
                return ("FBD".to_owned(), body);
            }
            "LDSource" => {
                parse_ld_source(child, &mut body);
                return ("LD".to_owned(), body);
            }
            "crypted" => {
                body.encrypted = true;
                return ("CRYPTED".to_owned(), body);
            }
            _ => {}
        }
    }
    ("UNKNOWN".to_owned(), body)
}

fn parse_fbd_source(node: roxmltree::Node, body: &mut SectionBody) {
    for net in elements(node) {
        if net.tag_name().name() != "networkFBD" {
            continue;
        }
        for elem in elements(net) {
            match elem.tag_name().name() {
                "FFBBlock" => body.fbd_blocks.push(parse_ffb_block(elem)),
                "linkFB" => {
                    if let Some(link) = parse_link_fb(elem) {
                        body.fbd_links.push(link);
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_ffb_block(node: roxmltree::Node) -> FbdBlock {
    let mut block = FbdBlock {
        type_name: node.attribute("typeName").unwrap_or_default().to_owned(),
        instance_name: opt_attr(node, "instanceName"),
        pos_x: None,
        pos_y: None,
        inputs: Vec::new(),
        outputs: Vec::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "objPosition" => {
                block.pos_x = child.attribute("posX").and_then(|v| v.parse().ok());
                block.pos_y = child.attribute("posY").and_then(|v| v.parse().ok());
            }
            "descriptionFFB" => {
                for pin in elements(child) {
                    let formal = pin
                        .attribute("formalParameter")
                        .unwrap_or_default()
                        .to_owned();
                    let effective = opt_attr(pin, "effectiveParameter");
                    let inverted = pin.attribute("invertedPin") == Some("true");
                    let entry = FbdPin {
                        formal,
                        effective,
                        inverted,
                    };
                    match pin.tag_name().name() {
                        "inputVariable" => block.inputs.push(entry),
                        "outputVariable" => block.outputs.push(entry),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    block
}

fn parse_link_fb(node: roxmltree::Node) -> Option<FbdLink> {
    let src = elements(node).find(|c| c.tag_name().name() == "linkSource")?;
    let dst = elements(node).find(|c| c.tag_name().name() == "linkDestination")?;
    Some(FbdLink {
        source_object: opt_attr(src, "parentObjectName"),
        source_pin: src.attribute("pinName").unwrap_or_default().to_owned(),
        dest_object: opt_attr(dst, "parentObjectName"),
        dest_pin: dst.attribute("pinName").unwrap_or_default().to_owned(),
    })
}

fn parse_ld_source(node: roxmltree::Node, body: &mut SectionBody) {
    for net in elements(node) {
        if net.tag_name().name() != "networkLD" {
            continue;
        }
        for elem in elements(net) {
            match elem.tag_name().name() {
                "typeLine" => {
                    if !elements(elem).any(|c| c.tag_name().name() == "emptyLine") {
                        body.rung_count += 1;
                    }
                    for desc in elem.descendants().filter(|n| n.is_element()) {
                        match desc.tag_name().name() {
                            "contact" => {
                                body.ld_elements.push(LdContactOrCoil {
                                    kind: "contact".to_owned(),
                                    subkind: desc
                                        .attribute("typeContact")
                                        .unwrap_or("openContact")
                                        .to_owned(),
                                    variable: opt_attr(desc, "contactVariableName"),
                                    expression: None,
                                });
                            }
                            "coil" => {
                                body.ld_elements.push(LdContactOrCoil {
                                    kind: "coil".to_owned(),
                                    subkind: desc
                                        .attribute("typeCoil")
                                        .unwrap_or("coil")
                                        .to_owned(),
                                    variable: opt_attr(desc, "coilVariableName"),
                                    expression: None,
                                });
                            }
                            "compareBlock" => {
                                body.ld_elements.push(LdContactOrCoil {
                                    kind: "compare".to_owned(),
                                    subkind: "compare".to_owned(),
                                    variable: None,
                                    expression: child_text(desc, "expression"),
                                });
                            }
                            "operateBlock" => {
                                body.ld_elements.push(LdContactOrCoil {
                                    kind: "operate".to_owned(),
                                    subkind: "operate".to_owned(),
                                    variable: None,
                                    expression: child_text(desc, "statement"),
                                });
                            }
                            "FFBBlock" => {
                                body.fbd_blocks.push(parse_ffb_block(desc));
                            }
                            _ => {}
                        }
                    }
                }
                "linkFB" => {
                    if let Some(link) = parse_link_fb(elem) {
                        body.fbd_links.push(link);
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_anim_table(node: roxmltree::Node) -> AnimTable {
    let mut table = AnimTable {
        name: node.attribute("name").unwrap_or_default().to_owned(),
        fm_id: opt_attr(node, "FMId"),
        comment: child_text(node, "comment"),
        elements: Vec::new(),
    };
    for desc in node.descendants().filter(|n| n.is_element()) {
        if desc.tag_name().name() == "elementDescription"
            && let Some(name) = opt_attr(desc, "name")
        {
            table.elements.push(AnimTableElement {
                name,
                type_name: opt_attr(desc, "typeName"),
                display_base: opt_attr(desc, "displayBase"),
            });
        }
    }
    table
}

fn parse_io_conf(node: roxmltree::Node, hw: &mut HardwareInfo) {
    for plc in elements(node) {
        if plc.tag_name().name() != "PLC" {
            continue;
        }
        hw.plc_family = opt_attr(plc, "autoRun")
            .and(None)
            .or_else(|| opt_attr(plc, "family"));
        for desc in plc.descendants().filter(|n| n.is_element()) {
            if desc.tag_name().name() == "partItem" {
                let part = opt_attr(desc, "partNumber").unwrap_or_default();
                let family = opt_attr(desc, "family");
                let version = opt_attr(desc, "version");
                let parent_tag = desc
                    .parent_element()
                    .map(|p| p.tag_name().name().to_owned())
                    .unwrap_or_default();
                if (parent_tag == "PLC"
                    || parent_tag == "CPU"
                    || part.starts_with("BME") && part.contains('P'))
                    && hw.cpu_part_number.is_none()
                    && !part.is_empty()
                {
                    hw.cpu_part_number = Some(part.clone());
                    hw.cpu_version = version.clone();
                    if hw.plc_family.is_none() {
                        hw.plc_family = family.clone();
                    }
                }
                if !part.is_empty() && parent_tag != "PLC" {
                    let slot = desc
                        .parent_element()
                        .and_then(|p| {
                            opt_attr(p, "slotNumber")
                                .or_else(|| opt_attr(p, "topoAddress"))
                                .or_else(|| opt_attr(p, "position"))
                        })
                        .unwrap_or_else(|| parent_tag.clone());
                    let rack = desc
                        .ancestors()
                        .find(|a| {
                            matches!(
                                a.tag_name().name(),
                                "rack" | "drop" | "bus" | "localBus" | "EIOBus"
                            )
                        })
                        .and_then(|a| {
                            opt_attr(a, "rackNumber")
                                .or_else(|| opt_attr(a, "topoAddress"))
                                .or_else(|| opt_attr(a, "name"))
                        })
                        .unwrap_or_else(|| "0".to_owned());
                    let mut details = BTreeMap::new();
                    if let Some(p) = desc.parent_element() {
                        for attr in p.attributes() {
                            if matches!(
                                attr.name(),
                                "topoAddress" | "slotNumber" | "task" | "ipAddress"
                            ) {
                                details.insert(attr.name().to_owned(), attr.value().to_owned());
                            }
                        }
                    }
                    hw.modules.push(HardwareModule {
                        rack,
                        slot,
                        part_number: part,
                        family,
                        version,
                        role: Some(parent_tag),
                        details,
                    });
                }
            }
        }
    }
}

fn parse_comm(node: roxmltree::Node, hw: &mut HardwareInfo) {
    for desc in node.descendants().filter(|n| n.is_element()) {
        let tag = desc.tag_name().name();
        if matches!(
            tag,
            "ethNet" | "ethernet" | "fipway" | "modbusPlus" | "netLink"
        ) {
            let name = opt_attr(desc, "name")
                .or_else(|| opt_attr(desc, "netName"))
                .unwrap_or_else(|| tag.to_owned());
            let mut props = BTreeMap::new();
            for attr in desc.attributes() {
                props.insert(attr.name().to_owned(), attr.value().to_owned());
            }
            // Look for IP configuration in child elements
            let mut ip = opt_attr(desc, "ipAddress").or_else(|| opt_attr(desc, "IPAddress"));
            let mut mask =
                opt_attr(desc, "subnetMask").or_else(|| opt_attr(desc, "subNetworkMask"));
            let mut gw = opt_attr(desc, "gatewayAddress").or_else(|| opt_attr(desc, "gateway"));
            for sub in desc.descendants().filter(|n| n.is_element()) {
                if ip.is_none() {
                    ip = opt_attr(sub, "IPAddress")
                        .or_else(|| opt_attr(sub, "ipAddress"))
                        .or_else(|| {
                            let a = sub.attribute("ip1")?;
                            let b = sub.attribute("ip2")?;
                            let c = sub.attribute("ip3")?;
                            let d = sub.attribute("ip4")?;
                            Some(format!("{a}.{b}.{c}.{d}"))
                        });
                }
                if mask.is_none() {
                    mask = opt_attr(sub, "subNetworkMask").or_else(|| opt_attr(sub, "subnetMask"));
                }
                if gw.is_none() {
                    gw = opt_attr(sub, "gatewayAddress").or_else(|| opt_attr(sub, "gateway"));
                }
            }
            if tag == "network" && ip.is_none() && props.is_empty() {
                continue;
            }
            hw.networks.push(CommNetwork {
                kind: tag.to_owned(),
                name,
                ip_address: ip,
                subnet_mask: mask,
                gateway: gw,
                properties: props,
            });
        }
    }
}

fn parse_io_screen(node: roxmltree::Node, screens: &mut Vec<ScreenDef>) {
    for child in elements(node) {
        match child.tag_name().name() {
            "screen" => screens.push(parse_screen_node(child, None)),
            "family" => {
                let fam = child.attribute("name").unwrap_or_default();
                for s in elements(child) {
                    if s.tag_name().name() == "screen" {
                        screens.push(parse_screen_node(s, Some(fam)));
                    }
                }
            }
            _ => {}
        }
    }
}

fn parse_screen_node(node: roxmltree::Node, family: Option<&str>) -> ScreenDef {
    let mut screen = ScreenDef {
        name: node.attribute("name").unwrap_or_default().to_owned(),
        family: family.map(str::to_owned),
        fm_id: opt_attr(node, "FMId"),
        width: node.attribute("screenX").and_then(|v| v.parse().ok()),
        height: node.attribute("screenY").and_then(|v| v.parse().ok()),
        bk_color: node.attribute("BKColor").and_then(|v| v.parse().ok()),
        val_screen: node.attribute("valScreen").and_then(|v| v.parse().ok()),
        comment: child_text(node, "comment"),
        objects: Vec::new(),
    };

    for child in elements(node) {
        if child.tag_name().name() != "object" {
            continue;
        }
        let object_id = child.attribute("objectID").unwrap_or_default().to_owned();
        let description = child
            .attribute("description")
            .unwrap_or_default()
            .to_owned();
        let decoded = decode_screen_object_desc(&description);
        let mut links = Vec::new();
        for link in elements(child) {
            let role = link.tag_name().name();
            if matches!(role, "varAnim" | "varPilot") {
                links.push(ScreenVarLink {
                    role: role.to_owned(),
                    name: link.attribute("name").unwrap_or_default().to_owned(),
                    type_name: link.attribute("typeName").unwrap_or_default().to_owned(),
                    description: opt_attr(link, "description"),
                });
            }
        }
        let idx = screen.objects.len();
        screen.objects.push(ScreenObject {
            index: idx,
            kind: classify_screen_object_id(&object_id).to_owned(),
            object_id,
            description,
            x: decoded.x,
            y: decoded.y,
            width: decoded.width,
            height: decoded.height,
            texts: decoded.texts,
            links,
        });
    }
    screen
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
pub fn decode_screen_object_desc(desc: &str) -> DecodedScreenObject {
    let mut parts = desc.split('|');
    let head = parts.next().unwrap_or("");
    let nums: Vec<i32> = head
        .split_whitespace()
        .take(6)
        .filter_map(|t| t.parse::<i32>().ok())
        .collect();

    let (x, y, w, h) = if nums.len() >= 4 {
        let (x1, y1, x2, y2) = (nums[0], nums[1], nums[2], nums[3]);
        if x2 >= x1 && y2 >= y1 && (x2 - x1) > 0 && (y2 - y1) > 0 {
            (Some(x1), Some(y1), Some(x2 - x1), Some(y2 - y1))
        } else if x2 > 0 && y2 > 0 {
            (Some(x1), Some(y1), Some(x2), Some(y2))
        } else {
            (
                Some(x1.min(x2)),
                Some(y1.min(y2)),
                Some((x2 - x1).abs()),
                Some((y2 - y1).abs()),
            )
        }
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

fn parse_settings(node: roxmltree::Node, out: &mut BTreeMap<String, String>) {
    for desc in node.descendants().filter(|n| n.is_element()) {
        if let (Some(name), Some(val)) = (
            desc.attribute("name").or_else(|| desc.attribute("Name")),
            desc.attribute("value").or_else(|| desc.attribute("Value")),
        ) {
            out.insert(name.to_owned(), val.to_owned());
        }
    }
}
