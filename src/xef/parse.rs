//! Pure-Rust parser for Control Expert `.XEF`, `.ZEF`, `.XFM`, `.XSY`, `.XVM`, `.XDD`, `.XDB`, `.XST`, `.XBD`, `.XLD`, `.XTB`.

use super::model::*;
use crate::error::{Error, Result};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Raw loaded exchange file (XML text plus optional `.ZEF` archive metadata).
#[derive(Debug, Clone)]
pub struct LoadedXml {
    pub xml: String,
    pub from_zef: bool,
    pub zef_xml_entry: Option<String>,
    pub zef_extra_entries: Vec<String>,
}

/// Maximum number of XML bytes accepted from a raw `.XEF` file or a decompressed `.ZEF` entry (256 MiB).
pub const MAX_XML_BYTES: u64 = 256 * 1024 * 1024;

/// Loads raw XML text from `.XEF`/`.XFM`/`.XSY`/etc. or extracts the inner `.xef` from a `.ZEF` ZIP archive.
pub fn load_xml_from_path(path: &Path) -> Result<LoadedXml> {
    load_xml_from_path_with_limit(path, MAX_XML_BYTES)
}

fn format_byte_limit(limit: u64) -> String {
    if limit >= 1024 * 1024 {
        format!("{} MiB", limit / (1024 * 1024))
    } else {
        format!("{limit} bytes")
    }
}

/// Same as [`load_xml_from_path`] with an explicit decompressed/raw XML byte cap.
pub fn load_xml_from_path_with_limit(path: &Path, limit: u64) -> Result<LoadedXml> {
    if !path.is_file() {
        return Err(Error::new(
            "file_error",
            format!("File does not exist: {}", path.display()),
        ));
    }
    let read_err = |e: std::io::Error| {
        Error::new(
            "file_error",
            format!("Could not read {}: {e}", path.display()),
        )
    };
    let mut file = std::fs::File::open(path).map_err(read_err)?;

    // ZIP magic bytes: PK (covers .ZEF and any zipped Control Expert archive).
    let mut magic = [0u8; 2];
    let magic_len = file.read(&mut magic).map_err(read_err)?;
    let is_zip = magic_len == 2 && magic == [0x50, 0x4B];
    file.seek(SeekFrom::Start(0)).map_err(read_err)?;
    if is_zip
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zef"))
    {
        return extract_from_zef(file, path, limit);
    }

    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(read_err)?;
    if bytes.len() as u64 > limit {
        return Err(Error::new(
            "file_too_large",
            format!(
                "{} exceeds the {} XML size limit",
                path.display(),
                format_byte_limit(limit)
            ),
        ));
    }

    let xml = decode_xml_bytes(&bytes)?;
    Ok(LoadedXml {
        xml,
        from_zef: false,
        zef_xml_entry: None,
        zef_extra_entries: Vec::new(),
    })
}

/// Rejects ZIP entry names that are absolute or contain `..` components (zip-slip).
pub fn validate_zef_entry_name(name: &str) -> Result<()> {
    let normalized = name.replace('\\', "/");
    let bytes = normalized.as_bytes();
    let absolute = normalized.starts_with('/')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic());
    if absolute || normalized.split('/').any(|c| c == "..") || normalized.contains('\0') {
        return Err(Error::new(
            "invalid_xef",
            format!("Unsafe entry path `{name}` inside .ZEF archive (absolute or `..` component)"),
        ));
    }
    Ok(())
}

fn extract_from_zef<R: Read + Seek>(reader: R, path: &Path, limit: u64) -> Result<LoadedXml> {
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| {
        Error::new(
            "invalid_xef",
            format!("Could not open .ZEF archive {}: {e}", path.display()),
        )
    })?;

    let mut xml_entry: Option<(usize, String)> = None;
    let mut extra_entries = Vec::new();

    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| {
            Error::new(
                "invalid_xef",
                format!("Corrupt .ZEF entry #{i} in {}: {e}", path.display()),
            )
        })?;
        let name = entry.name().to_owned();
        validate_zef_entry_name(&name)?;
        if entry.is_dir() || name.ends_with('/') || name.ends_with('\\') {
            continue;
        }
        if xml_entry.is_none()
            && (name.to_ascii_lowercase().ends_with(".xef")
                || name.eq_ignore_ascii_case("unitpro.xef"))
        {
            xml_entry = Some((i, name));
        } else {
            extra_entries.push(name);
        }
    }

    let Some((xml_index, xml_name)) = xml_entry else {
        return Err(Error::new(
            "invalid_xef",
            format!("No .xef entry found inside .ZEF archive {}", path.display()),
        ));
    };

    let too_large = || {
        Error::new(
            "file_too_large",
            format!(
                "{xml_name} inside {} exceeds the {} decompressed XML limit (possible zip bomb)",
                path.display(),
                format_byte_limit(limit)
            ),
        )
    };
    let entry = archive.by_index(xml_index).map_err(|e| {
        Error::new(
            "invalid_xef",
            format!("Could not read {xml_name} from {}: {e}", path.display()),
        )
    })?;
    if entry.size() > limit {
        return Err(too_large());
    }
    let mut xml_bytes = Vec::new();
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut xml_bytes)
        .map_err(|e| {
            Error::new(
                "invalid_xef",
                format!("Failed reading {xml_name} from {}: {e}", path.display()),
            )
        })?;
    if xml_bytes.len() as u64 > limit {
        return Err(too_large());
    }

    let xml = decode_xml_bytes(&xml_bytes)?;
    Ok(LoadedXml {
        xml,
        from_zef: true,
        zef_xml_entry: Some(xml_name),
        zef_extra_entries: extra_entries,
    })
}

/// Windows-1252 mapping for bytes `0x80..=0x9F` (undefined slots map to the same C1 code point).
const WIN1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

fn decode_win1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => WIN1252_HIGH[(b - 0x80) as usize],
            _ => b as char,
        })
        .collect()
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::new(
            "invalid_xef",
            "Malformed UTF-16 XML: odd number of bytes",
        ));
    }
    let units = bytes.as_chunks::<2>().0.iter().map(|c| {
        if little_endian {
            u16::from_le_bytes([c[0], c[1]])
        } else {
            u16::from_be_bytes([c[0], c[1]])
        }
    });
    char::decode_utf16(units)
        .collect::<std::result::Result<String, _>>()
        .map_err(|e| {
            Error::new(
                "invalid_xef",
                format!("Malformed UTF-16 XML: invalid surrogate ({e})"),
            )
        })
}

/// Decodes UTF-8 (with optional BOM), UTF-16LE/BE (BOM or `<` sniffing), or Windows-1252 fallback.
pub fn decode_xml_bytes(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest)
            .map(str::to_owned)
            .map_err(|e| Error::new("invalid_xef", format!("Malformed UTF-8 XML after BOM: {e}")));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    // BOM-less UTF-16 whose first character is `<`.
    if bytes.len() >= 4 && bytes[0] == b'<' && bytes[1] == 0 && bytes[2] != 0 && bytes[3] == 0 {
        return decode_utf16(bytes, true);
    }
    if bytes.len() >= 4 && bytes[0] == 0 && bytes[1] == b'<' && bytes[2] == 0 && bytes[3] != 0 {
        return decode_utf16(bytes, false);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok(s.to_owned()),
        // Windows-1252 fallback (common in older Unity Pro exports).
        Err(_) => Ok(decode_win1252(bytes)),
    }
}

/// Rewrites a non-UTF-8 `encoding="..."` pseudo-attribute of the XML declaration to `UTF-8`,
/// so text that has been decoded to a Rust `String` can be written back as UTF-8 bytes.
pub fn normalize_xml_prolog_to_utf8(xml: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let body = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let lead_ws = body.len() - body.trim_start().len();
    let trimmed = &body[lead_ws..];
    if !trimmed.starts_with("<?xml") {
        return Cow::Borrowed(body);
    }
    let Some(decl_len) = trimmed.find("?>") else {
        return Cow::Borrowed(body);
    };
    let decl = &trimmed[..decl_len];
    let Some(enc_pos) = decl.find("encoding") else {
        return Cow::Borrowed(body);
    };
    let after = &decl[enc_pos + "encoding".len()..];
    let after_trim = after.trim_start();
    let Some(after_eq) = after_trim.strip_prefix('=') else {
        return Cow::Borrowed(body);
    };
    let after_eq_trim = after_eq.trim_start();
    let Some(quote) = after_eq_trim
        .chars()
        .next()
        .filter(|c| *c == '"' || *c == '\'')
    else {
        return Cow::Borrowed(body);
    };
    let value_rest = &after_eq_trim[1..];
    let Some(value_len) = value_rest.find(quote) else {
        return Cow::Borrowed(body);
    };
    let value = &value_rest[..value_len];
    if value.eq_ignore_ascii_case("utf-8") {
        return Cow::Borrowed(body);
    }
    // Absolute offset of the value inside `body`.
    let value_start = value_rest.as_ptr() as usize - body.as_ptr() as usize;
    let mut out = String::with_capacity(body.len());
    out.push_str(&body[..value_start]);
    out.push_str("UTF-8");
    out.push_str(&body[value_start + value_len..]);
    Cow::Owned(out)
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
        cached_xref: std::sync::OnceLock::new(),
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
            "IOConf" => {
                parse_io_conf(child, &mut proj.hardware);
                proj.hardware.device_ddts.extend(
                    child
                        .descendants()
                        .filter(|n| n.tag_name().name() == "deviceDDT")
                        .filter_map(|n| opt_attr(n, "implInstName")),
                );
            }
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

/// Concatenates every direct text/CDATA child of `node` (roxmltree's `Node::text()` only returns
/// the first one, which truncates content after an XML comment or processing instruction).
fn element_text(node: roxmltree::Node) -> Option<String> {
    let mut out: Option<String> = None;
    for t in node.children().filter(|c| c.is_text()) {
        out.get_or_insert_with(String::new)
            .push_str(t.text().unwrap_or_default());
    }
    out
}

fn child_text(node: roxmltree::Node, tag: &str) -> Option<String> {
    elements(node)
        .find(|c| c.tag_name().name() == tag)
        .and_then(element_text)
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
        element_aliases: BTreeMap::new(),
    };
    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => var.comment = Some(element_text(child).unwrap_or_default()),
            "attribute" => {
                if let (Some(k), Some(v)) = (child.attribute("name"), child.attribute("value")) {
                    var.attributes.insert(k.to_owned(), v.to_owned());
                }
            }
            "variableInit" => {
                var.initial_value = child.attribute("value").map(str::to_owned);
            }
            "instanceElementDesc" => {
                collect_instance_elements(
                    child,
                    "",
                    &mut var.element_inits,
                    &mut var.element_aliases,
                );
            }
            _ => {}
        }
    }
    var
}

fn collect_instance_elements(
    node: roxmltree::Node,
    prefix: &str,
    inits: &mut BTreeMap<String, String>,
    aliases: &mut BTreeMap<String, String>,
) {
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
                if let Some(t) = element_text(child) {
                    inits.insert(full.clone(), t);
                }
            }
            "attribute"
                if child
                    .attribute("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case("Alias")) =>
            {
                if let Some(alias) = opt_attr(child, "value") {
                    aliases.insert(full.clone(), alias);
                }
            }
            "instanceElementDesc" => collect_instance_elements(child, &full, inits, aliases),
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
            "comment" => ddt.comment = Some(element_text(child).unwrap_or_default()),
            "array" => ddt.array_def = element_text(child).map(|s| s.trim().to_owned()),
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

    // `<ExternalToolsOnly>` mirrors the primary parameter lists; use it only as a fallback.
    let mut mirror_inputs = Vec::new();
    let mut mirror_inouts = Vec::new();
    let mut mirror_outputs = Vec::new();
    let mut mirror_public = Vec::new();

    for child in elements(node) {
        match child.tag_name().name() {
            "comment" => dfb.comment = Some(element_text(child).unwrap_or_default()),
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
                        "inputParameters" => collect_vars(sub, &mut mirror_inputs),
                        "inOutParameters" => collect_vars(sub, &mut mirror_inouts),
                        "outputParameters" => collect_vars(sub, &mut mirror_outputs),
                        "publicLocalVariables" => collect_vars(sub, &mut mirror_public),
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
    if dfb.inputs.is_empty() {
        dfb.inputs = mirror_inputs;
    }
    if dfb.inouts.is_empty() {
        dfb.inouts = mirror_inouts;
    }
    if dfb.outputs.is_empty() {
        dfb.outputs = mirror_outputs;
    }
    if dfb.public_vars.is_empty() {
        dfb.public_vars = mirror_public;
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
            "chartSource" | "macroSource" => parse_sfc_chart(child, &mut sec.body),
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

fn parse_sfc_chart(chart: roxmltree::Node, body: &mut SectionBody) {
    for node in chart.descendants().filter(|n| n.is_element()) {
        match node.tag_name().name() {
            "step" => {
                let step = node.attribute("stepName").unwrap_or_default();
                if !step.is_empty() {
                    body.sfc_steps.push(step.to_owned());
                }
                if let Some(variable) = child_name(node, "varName") {
                    body.sfc_step_times.push(SfcStepTimes {
                        step: step.to_owned(),
                        variable,
                    });
                }
                for action in elements(node).filter(|n| n.tag_name().name() == "action") {
                    let (kind, name) = elements(action)
                        .find(|n| n.tag_name().name() == "actionName")
                        .and_then(sfc_operand)
                        .unwrap_or_default();
                    body.sfc_actions.push(SfcStepAction {
                        step: step.to_owned(),
                        qualifier: action.attribute("qualifier").unwrap_or_default().to_owned(),
                        kind,
                        name,
                        time: elements(action)
                            .find(|n| n.tag_name().name() == "tValue")
                            .and_then(|t| child_name(t, "tVariable")),
                    });
                }
            }
            "transition" => {
                let condition =
                    elements(node).find(|n| n.tag_name().name() == "transitionCondition");
                let (kind, name) = match condition.and_then(sfc_operand) {
                    Some((kind, name)) => (kind, Some(name)),
                    None => ("none".to_owned(), None),
                };
                body.sfc_transitions.push(SfcTransition {
                    kind,
                    condition: name,
                    inverted: condition
                        .and_then(|c| c.attribute("invertLogic"))
                        .is_some_and(|v| v == "true" || v == "1"),
                    comment: child_text(node, "comment"),
                });
            }
            "jumpSFC" => {
                if let Some(target) = opt_attr(node, "stepName") {
                    body.sfc_jumps.push(target);
                }
            }
            _ => {}
        }
    }
}

/// Trimmed text of the child `tag`; `None` when missing or empty.
fn child_name(node: roxmltree::Node, tag: &str) -> Option<String> {
    child_text(node, tag)
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

/// Kind and text of the operand inside `<actionName>` or `<transitionCondition>`.
fn sfc_operand(node: roxmltree::Node) -> Option<(String, String)> {
    [
        ("variableName", "variable"),
        ("sectionName", "section"),
        ("boolLiteral", "literal"),
        ("directAddress", "address"),
    ]
    .into_iter()
    .find_map(|(tag, kind)| child_name(node, tag).map(|name| (kind.to_owned(), name)))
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
                body.text = Some(element_text(child).unwrap_or_default());
                return ("ST".to_owned(), body);
            }
            "ILSource" => {
                body.text = Some(element_text(child).unwrap_or_default());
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
        hw.plc_family = opt_attr(plc, "family");
        for desc in plc.descendants().filter(|n| n.is_element()) {
            if desc.tag_name().name() == "partItem" {
                let part = opt_attr(desc, "partNumber").unwrap_or_default();
                let family = opt_attr(desc, "family");
                let version = opt_attr(desc, "version");
                let parent_tag = desc
                    .parent_element()
                    .map(|p| p.tag_name().name().to_owned())
                    .unwrap_or_default();
                if (parent_tag == "PLC" || parent_tag == "CPU" || is_cpu_part_number(&part))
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

/// Heuristic for CPU catalogue references (Modicon M580/M340/Quantum, Premium).
fn is_cpu_part_number(part: &str) -> bool {
    let up = part.to_ascii_uppercase();
    ["BMEP58", "BMEH58", "BMXP34", "140CPU", "TSXP57", "TSXH57"]
        .iter()
        .any(|p| up.starts_with(p))
}

fn is_comm_network_tag(tag: &str) -> bool {
    matches!(
        tag,
        "ethNet" | "ethernet" | "fipway" | "modbusPlus" | "netLink"
    )
}

fn parse_comm(node: roxmltree::Node, hw: &mut HardwareInfo) {
    for desc in node.descendants().filter(|n| n.is_element()) {
        let tag = desc.tag_name().name();
        // Nested network tags are folded into their outermost network (avoids double counting).
        let nested = desc
            .ancestors()
            .skip(1)
            .take_while(|a| *a != node)
            .any(|a| a.is_element() && is_comm_network_tag(a.tag_name().name()));
        if is_comm_network_tag(tag) && !nested {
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
            kind: if description.trim_start().starts_with('(') {
                classify_bracketed_object_id(&object_id)
            } else {
                classify_screen_object_id(&object_id)
            }
            .to_owned(),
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
