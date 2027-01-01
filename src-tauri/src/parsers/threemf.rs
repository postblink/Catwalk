//! 3MF parser.
//!
//! A 3MF is a ZIP container. We pull three things out of it:
//!   1. An embedded preview PNG (slicers render one when saving a project).
//!   2. Slicer-specific print metadata (print time, filament weight/type, plate
//!      count, nozzle/layer settings) from the slicer config files.
//!   3. Mesh stats (bounding box, triangle count) of what the model document
//!      builds, see `threemf_mesh`.
//!
//! Everything is best-effort: a plain (non-slicer) 3MF still yields mesh stats,
//! and a malformed sub-document is skipped rather than failing the whole parse.

use super::threemf_mesh;
use quick_xml::events::Event;
use quick_xml::Reader;
use quick_xml::XmlVersion;
use std::io::Read;
use std::path::Path;

/// Upper bounds on how much of a single archive entry is inflated into memory.
///
/// A 3MF is a ZIP, and deflate can expand a few kilobytes into gigabytes. Every
/// file in a library is parsed during a scan, so one hostile or corrupt download
/// must not be able to exhaust memory. An entry over its cap is skipped and the
/// rest of the file is still indexed.
const MAX_THUMBNAIL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 64 * 1024 * 1024;

/// What we managed to extract from a 3MF file.
#[derive(Debug, Default, Clone)]
pub struct ThreeMfData {
    /// Refined format string for `model_metadata.format`:
    /// `3mf-bambu` | `3mf-orca` | `3mf-prusa` | `3mf-cura` | `3mf`.
    pub format: String,
    pub plate_count: Option<i64>,
    pub print_time_seconds: Option<i64>,
    pub filament_grams: Option<f64>,
    pub filament_types: Vec<String>,
    pub nozzle_diameter: Option<f64>,
    pub layer_height: Option<f64>,
    /// `(min_xyz, max_xyz)` in millimeters, in build coordinates.
    pub bbox: Option<([f64; 3], [f64; 3])>,
    pub triangle_count: Option<i64>,
    /// Raw bytes of the best embedded preview PNG, if any.
    pub thumbnail_png: Option<Vec<u8>>,
}

/// Read only the embedded preview PNG from a 3MF, skipping the model and
/// slicer metadata. Used to rebuild a missing thumbnail for a file whose index
/// row is otherwise current (for example after restoring a backup).
pub fn read_thumbnail(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|name| name.ok())
        .map(|s| s.into_owned())
        .collect();
    Ok(pick_thumbnail(&mut zip, &names))
}

/// Parse a 3MF file at `path`. Returns `Err` only if the file cannot be opened
/// as a ZIP at all; any partial content is otherwise returned best-effort.
pub fn parse(path: &Path) -> std::io::Result<ThreeMfData> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    // Snapshot entry names so we can look entries up without fighting the
    // borrow checker over the archive's mutable `by_name`/`by_index`.
    // (zip 9 reports per-entry name errors; entries with undecodable names are skipped.)
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|name| name.ok())
        .map(|s| s.to_string())
        .collect();

    let mut data = ThreeMfData {
        // 1. Embedded thumbnail: pick the PNG with the largest pixel area.
        thumbnail_png: pick_thumbnail(&mut zip, &names),
        ..Default::default()
    };

    // 2. Slicer metadata + flavor detection.
    let flavor = detect_flavor(&names, &mut zip);
    data.format = flavor.as_str().to_string();

    let mut slice_entries = names
        .iter()
        .filter(|name| name.eq_ignore_ascii_case("Metadata/slice_info.config"));
    let can_fall_back = match slice_entries.next() {
        None => true,
        Some(name) => match read_entry_bytes(&mut zip, name, MAX_CONFIG_BYTES) {
            Some(bytes) => {
                let xml = String::from_utf8_lossy(&bytes);
                let complete = parse_slice_info(&xml, &mut data);
                complete
                    && matches!(xml, std::borrow::Cow::Borrowed(_))
                    && slice_entries.next().is_none()
            }
            None => false,
        },
    };
    if can_fall_back && data.plate_count.is_none() && matches!(flavor, Flavor::Bambu | Flavor::Orca)
    {
        data.plate_count = read_model_settings_plate_count(&mut zip, &names);
    }
    if let Some(json) = read_entry_str(
        &mut zip,
        &names,
        "Metadata/project_settings.config",
        MAX_CONFIG_BYTES,
    ) {
        parse_project_settings(&json, &mut data);
    }

    // 3. Mesh stats from the model document.
    if let Some(model_name) = find_model_document(&names) {
        let stats = threemf_mesh::mesh_stats(&mut zip, &names, &model_name);
        data.bbox = stats.bbox;
        data.triangle_count = stats.triangle_count;
    }

    Ok(data)
}

/// Slicer flavor inferred from container contents.
#[derive(Debug, Clone, Copy)]
enum Flavor {
    Bambu,
    Orca,
    Prusa,
    Cura,
    Generic,
}

impl Flavor {
    fn as_str(self) -> &'static str {
        match self {
            Flavor::Bambu => "3mf-bambu",
            Flavor::Orca => "3mf-orca",
            Flavor::Prusa => "3mf-prusa",
            Flavor::Cura => "3mf-cura",
            Flavor::Generic => "3mf",
        }
    }
}

fn detect_flavor<R: Read + std::io::Seek>(
    names: &[String],
    zip: &mut zip::ZipArchive<R>,
) -> Flavor {
    let has = |needle: &str| names.iter().any(|n| n.eq_ignore_ascii_case(needle));
    let has_prefix = |prefix: &str| {
        names.iter().any(|n| {
            n.to_ascii_lowercase()
                .starts_with(&prefix.to_ascii_lowercase())
        })
    };

    // Prusa keeps its config under a Slic3r_PE namespace and thumbnails in
    // Metadata/thumbnail/.
    if has("Metadata/Slic3r_PE.config")
        || has("Metadata/Slic3r_PE_model.config")
        || has_prefix("Metadata/thumbnail/")
    {
        return Flavor::Prusa;
    }

    // Bambu Studio and OrcaSlicer share the slice_info.config / project_settings
    // layout. Disambiguate via the "Application" header in slice_info.config.
    if has("Metadata/slice_info.config") || has("Metadata/project_settings.config") {
        if let Some(xml) =
            read_entry_str(zip, names, "Metadata/slice_info.config", MAX_CONFIG_BYTES)
        {
            let lower = xml.to_ascii_lowercase();
            if lower.contains("orca") {
                return Flavor::Orca;
            }
            if lower.contains("bambu") {
                return Flavor::Bambu;
            }
        }
        // Default the shared layout to Bambu (its dialect originated it).
        return Flavor::Bambu;
    }

    if has("Metadata/Cura.png") || (has("Metadata/thumbnail.png") && has_prefix("Cura")) {
        return Flavor::Cura;
    }

    Flavor::Generic
}

/// Read a named zip entry as a UTF-8 string, lossily. `None` if it is missing,
/// unreadable, or inflates past `limit` bytes.
fn read_entry_str<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    names: &[String],
    target: &str,
    limit: u64,
) -> Option<String> {
    let actual = names.iter().find(|n| n.eq_ignore_ascii_case(target))?;
    let buf = read_entry_bytes(zip, actual, limit)?;
    Some(match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// Read a named zip entry as raw bytes. `None` if it is missing, unreadable, or
/// inflates past `limit` bytes.
///
/// The size recorded in the archive is only a hint (it can be wrong or forged),
/// so the limit is enforced on the bytes actually produced.
fn read_entry_bytes<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Option<Vec<u8>> {
    let f = zip.by_name(name).ok()?;
    if f.size() > limit {
        tracing::warn!("skipping oversized 3mf entry {name} ({} bytes)", f.size());
        return None;
    }
    let mut buf = Vec::new();
    f.take(limit.saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > limit {
        tracing::warn!("skipping 3mf entry {name}: larger than its header claims");
        return None;
    }
    Some(buf)
}

/// Read just enough of a PNG entry to learn its pixel dimensions.
fn read_png_dimensions<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Option<(u32, u32)> {
    let mut head = Vec::with_capacity(24);
    zip.by_name(name)
        .ok()?
        .take(24)
        .read_to_end(&mut head)
        .ok()?;
    png_dimensions(&head)
}

/// Choose the embedded preview PNG with the largest pixel area that fits under
/// the thumbnail size cap.
fn pick_thumbnail<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    names: &[String],
) -> Option<Vec<u8>> {
    let mut candidates: Vec<(u64, &String)> = Vec::new();
    for name in names {
        if !name.to_ascii_lowercase().ends_with(".png") {
            continue;
        }
        if let Some((w, h)) = read_png_dimensions(zip, name) {
            candidates.push((w as u64 * h as u64, name));
        }
    }
    // Largest first; a stable sort keeps archive order between equal areas.
    candidates.sort_by_key(|(area, _)| std::cmp::Reverse(*area));
    candidates
        .into_iter()
        .find_map(|(_, name)| read_entry_bytes(zip, name, MAX_THUMBNAIL_BYTES))
}

/// Read width/height from a PNG's IHDR chunk without decoding the image.
fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // 8-byte signature, then a length+type (8 bytes) before IHDR's 13-byte data.
    // Width is at offset 16, height at offset 20 (big-endian u32s).
    const SIG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

/// The primary model document is named in `_rels/.rels`, but in practice it is
/// always `3D/3dmodel.model`. Fall back to any `.model` under `3D/`.
fn find_model_document(names: &[String]) -> Option<String> {
    if let Some(n) = names
        .iter()
        .find(|n| n.eq_ignore_ascii_case("3D/3dmodel.model"))
    {
        return Some(n.clone());
    }
    names
        .iter()
        .find(|n| {
            let l = n.to_ascii_lowercase();
            l.starts_with("3d/") && l.ends_with(".model")
        })
        .cloned()
}

/// Parse Bambu/Orca `slice_info.config` (XML): plate count, print time, weight,
/// filament types. Return whether a complete config was read, so an unreadable
/// or truncated config is not mistaken for a project with no sliced plates.
fn parse_slice_info(xml: &str, data: &mut ThreeMfData) -> bool {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut depth = 0usize;
    let mut saw_config = false;
    let mut structurally_valid = true;

    let mut plate_count = 0i64;
    let mut total_seconds = 0i64;
    let mut total_grams = 0f64;
    let mut saw_time = false;
    let mut saw_weight = false;
    let mut filaments: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    let complete = loop {
        let position = reader.buffer_position();
        let event = reader.read_event_into(&mut buf);
        match event {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let tag = e.name();
                let tag = tag.as_ref();
                if depth == 0 {
                    structurally_valid &= !saw_config && tag == "config";
                    saw_config = true;
                }
                if matches!(event, Ok(Event::Start(_))) {
                    depth += 1;
                }
                if plate_count == 0 && structurally_valid {
                    structurally_valid = e.attributes().all(|attr| attr.is_ok());
                }
                if tag == "plate" {
                    plate_count += 1;
                } else if tag == "metadata" {
                    let (mut key, mut value) = (None, None);
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "key" => {
                                key = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)
                                        .unwrap_or_default()
                                        .into_owned(),
                                )
                            }
                            "value" => {
                                value = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)
                                        .unwrap_or_default()
                                        .into_owned(),
                                )
                            }
                            _ => {}
                        }
                    }
                    if let (Some(k), Some(v)) = (key, value) {
                        match k.as_str() {
                            "prediction" => {
                                if let Ok(s) = v.parse::<f64>() {
                                    total_seconds += s.round() as i64;
                                    saw_time = true;
                                }
                            }
                            "weight" => {
                                if let Ok(g) = v.parse::<f64>() {
                                    total_grams += g;
                                    saw_weight = true;
                                }
                            }
                            _ => {}
                        }
                    }
                } else if tag == "filament" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "type" {
                            let t = attr
                                .normalized_value(XmlVersion::Implicit1_0)
                                .unwrap_or_default()
                                .into_owned();
                            if !t.is_empty() && !filaments.contains(&t) {
                                filaments.push(t);
                            }
                        }
                    }
                }
            }
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(Event::DocType(_)) => structurally_valid = false,
            Ok(Event::Decl(decl)) if position != 0 || decl.version().is_err() => {
                structurally_valid = false;
            }
            Ok(Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)) if depth == 0 => {
                structurally_valid = false;
            }
            Ok(Event::Eof) => break structurally_valid && saw_config && depth == 0,
            Err(_) => break false,
            _ => {}
        }
        buf.clear();
    };

    if plate_count > 0 {
        data.plate_count = Some(plate_count);
    }
    if saw_time {
        data.print_time_seconds = Some(total_seconds);
    }
    if saw_weight {
        data.filament_grams = Some(total_grams);
    }
    if !filaments.is_empty() {
        data.filament_types = filaments;
    }
    complete
}

/// Unsliced Bambu/Orca projects can still record build plates in model settings.
fn read_model_settings_plate_count<R: Read + std::io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    names: &[String],
) -> Option<i64> {
    let mut candidates = names
        .iter()
        .filter(|name| name.eq_ignore_ascii_case("Metadata/model_settings.config"));
    let name = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let bytes = read_entry_bytes(zip, name, MAX_CONFIG_BYTES)?;
    model_settings_plate_count(std::str::from_utf8(&bytes).ok()?)
}

fn model_settings_plate_count(xml: &str) -> Option<i64> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_comments = true;
    reader.config_mut().trim_text(true);
    let mut saw_config = false;
    let mut depth = 0usize;
    let mut in_plate = false;
    let mut plate_id = None;
    let mut plate_ids = std::collections::HashSet::new();

    loop {
        let position = reader.buffer_position();
        let event = reader.read_event().ok()?;
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                let name = element.name();
                let name = name.as_ref();
                if depth == 0 {
                    if saw_config || name != "config" {
                        return None;
                    }
                    saw_config = true;
                } else if depth == 1 && name == "plate" {
                    if matches!(event, Event::Empty(_)) {
                        return None; // A direct plate without an ID makes the count ambiguous.
                    }
                    in_plate = true;
                }

                let is_plate_metadata = depth == 2 && in_plate && name == "metadata";
                let (mut key, mut value) = (None, None);
                for attribute in element.attributes() {
                    let attribute = attribute.ok()?;
                    if attribute.value.contains('<') {
                        return None;
                    }
                    let decoded = attribute.normalized_value(XmlVersion::Implicit1_0).ok()?;
                    if is_plate_metadata {
                        match attribute.key.as_ref() {
                            "key" => key = Some(decoded),
                            "value" => value = Some(decoded),
                            _ => {}
                        }
                    }
                }
                if matches!(key.as_deref(), Some("plater_id" | "plate_id")) {
                    let id = value?.parse::<i64>().ok().filter(|id| *id > 0)?;
                    if plate_id.replace(id).is_some() {
                        return None;
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => {
                // quick-xml checks matching end names; the depth check at EOF
                // also catches files truncated after an otherwise valid plate.
                if depth == 2 && in_plate {
                    if !plate_ids.insert(plate_id.take()?) {
                        return None;
                    }
                    in_plate = false;
                }
                depth = depth.checked_sub(1)?;
            }
            Event::Eof => {
                return (saw_config && depth == 0 && !plate_ids.is_empty())
                    .then_some(plate_ids.len() as i64);
            }
            Event::DocType(_) => return None,
            Event::Decl(decl) if position != 0 || decl.version().is_err() => return None,
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) if depth == 0 => return None,
            _ => {}
        }
    }
}

/// Parse Bambu/Orca `project_settings.config` (JSON): nozzle diameter, layer
/// height, and filament types (fallback if slice_info had none).
fn parse_project_settings(json: &str, data: &mut ThreeMfData) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };

    // Values are often strings or arrays-of-strings in slicer JSON.
    let first_f64 = |val: &serde_json::Value| -> Option<f64> {
        match val {
            serde_json::Value::String(s) => s.parse::<f64>().ok(),
            serde_json::Value::Number(n) => n.as_f64(),
            serde_json::Value::Array(a) => a.first().and_then(|x| match x {
                serde_json::Value::String(s) => s.parse::<f64>().ok(),
                serde_json::Value::Number(n) => n.as_f64(),
                _ => None,
            }),
            _ => None,
        }
    };

    if data.nozzle_diameter.is_none() {
        if let Some(d) = v.get("nozzle_diameter").and_then(first_f64) {
            data.nozzle_diameter = Some(d);
        }
    }
    if data.layer_height.is_none() {
        if let Some(h) = v.get("layer_height").and_then(first_f64) {
            data.layer_height = Some(h);
        }
    }
    if data.filament_types.is_empty() {
        if let Some(serde_json::Value::Array(arr)) = v.get("filament_type") {
            let types: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if !types.is_empty() {
                data.filament_types = dedup_preserve(types);
            }
        }
    }
}

fn dedup_preserve(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|i| seen.insert(i.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    /// Build a minimal slicer-style 3MF in a temp file and return its path.
    fn write_3mf(name: &str, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("catwalk-3mf-{}-{}", std::process::id(), name));
        let f = std::fs::File::create(&p).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (n, bytes) in entries {
            zw.start_file(*n, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
        p
    }

    /// A 1x1 (tiny) and a larger fake PNG: valid signature + IHDR with given dims.
    fn fake_png(w: u32, h: u32) -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        v.extend_from_slice(&13u32.to_be_bytes()); // IHDR length
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth/color/etc.
        v
    }

    const MODEL_XML: &str = r#"<?xml version="1.0"?>
<model unit="millimeter">
 <resources>
  <object id="1" type="model">
   <mesh>
    <vertices>
     <vertex x="0" y="0" z="0"/>
     <vertex x="10" y="20" z="5"/>
     <vertex x="-3" y="2" z="8"/>
    </vertices>
    <triangles>
     <triangle v1="0" v2="1" v3="2"/>
    </triangles>
   </mesh>
  </object>
 </resources>
</model>"#;

    const SLICE_INFO: &str = r##"<?xml version="1.0"?>
<config>
 <header>
  <header_item key="X-BBL-Application" value="BambuStudio-1.8"/>
 </header>
 <plate>
  <metadata key="index" value="1"/>
  <metadata key="prediction" value="3600"/>
  <metadata key="weight" value="12.5"/>
  <filament id="1" type="PLA" color="#000" used_g="12.5"/>
 </plate>
</config>"##;

    const PROJECT_SETTINGS: &str = r#"{
  "nozzle_diameter": ["0.4"],
  "layer_height": "0.2",
  "filament_type": ["PLA", "PLA"]
}"#;

    const EMPTY_SLICE_INFO: &str = r#"<?xml version="1.0"?>
<config><header><header_item key="X-BBL-Application" value="OrcaSlicer"/></header></config>"#;

    const MODEL_SETTINGS: &str = r#"<?xml version="1.0"?>
<config>
 <object><plate><metadata key="plate_id" value="99"/></plate></object>
 <plate><metadata value="2" key="plater_id"/></plate>
 <plate><metadata key="plate_id" value="7"></metadata>
        <metadata key="prediction" value="1234"/>
        <model_instance><metadata key="plate_id" value="99"/></model_instance></plate>
</config>"#;

    #[test]
    fn unsliced_orca_counts_direct_model_settings_plates_without_print_time() {
        let p = write_3mf(
            "unsliced-orca.3mf",
            &[
                ("Metadata/slice_info.config", EMPTY_SLICE_INFO.as_bytes()),
                ("Metadata/model_settings.config", MODEL_SETTINGS.as_bytes()),
            ],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.format, "3mf-orca");
        assert_eq!(d.plate_count, Some(2));
        assert_eq!(d.print_time_seconds, None);
    }

    #[test]
    fn unsliced_bambu_can_lack_a_slice_info_entry() {
        let p = write_3mf(
            "unsliced-bambu.3mf",
            &[
                (
                    "Metadata/project_settings.config",
                    PROJECT_SETTINGS.as_bytes(),
                ),
                ("Metadata/model_settings.config", MODEL_SETTINGS.as_bytes()),
            ],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.format, "3mf-bambu");
        assert_eq!(d.plate_count, Some(2));
    }

    #[test]
    fn truncated_slice_info_is_not_evidence_of_an_unsliced_project() {
        let p = write_3mf(
            "truncated-slice-info.3mf",
            &[
                ("Metadata/slice_info.config", b"<config><header/>"),
                ("Metadata/model_settings.config", MODEL_SETTINGS.as_bytes()),
            ],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.plate_count, None);
    }

    #[test]
    fn slice_info_takes_priority_over_model_settings() {
        let p = write_3mf(
            "slice-priority.3mf",
            &[
                ("Metadata/slice_info.config", SLICE_INFO.as_bytes()),
                ("Metadata/model_settings.config", MODEL_SETTINGS.as_bytes()),
            ],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.plate_count, Some(1));
        assert_eq!(d.print_time_seconds, Some(3600));
    }

    #[test]
    fn generic_3mf_does_not_use_model_settings() {
        let p = write_3mf(
            "generic-model-settings.3mf",
            &[("Metadata/model_settings.config", MODEL_SETTINGS.as_bytes())],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.format, "3mf");
        assert_eq!(d.plate_count, None);
    }

    #[test]
    fn invalid_model_settings_do_not_yield_partial_plate_counts() {
        let valid = r#"<plate><metadata key="plater_id" value="1"/></plate>"#;
        let invalid = [
            format!("<config>{valid}<plate/></config>"),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="01"/></plate></config>"#
            ),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="0"/></plate></config>"#
            ),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="-2"/></plate></config>"#
            ),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="2x"/></plate></config>"#
            ),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="2" value="3"/></plate></config>"#
            ),
            format!(
                r#"<config>{valid}<plate><metadata key="plate_id" value="2"/><metadata key="plater_id" value="3"/></plate></config>"#
            ),
            format!("<config>{valid}"),
            format!("<config>{valid}</wrong>"),
            format!("<config>{valid}</config><config/>"),
            format!("<other>{valid}</other>"),
            format!("<config><object>{valid}</object></config>"),
        ];
        for (i, model_settings) in invalid.iter().enumerate() {
            let p = write_3mf(
                &format!("invalid-model-settings-{i}.3mf"),
                &[
                    ("Metadata/slice_info.config", EMPTY_SLICE_INFO.as_bytes()),
                    ("Metadata/model_settings.config", model_settings.as_bytes()),
                ],
            );
            let d = parse(&p).unwrap();
            std::fs::remove_file(&p).unwrap();
            assert_eq!(d.plate_count, None, "{model_settings}");
        }
    }

    #[test]
    fn oversized_model_settings_do_not_supply_plate_count() {
        let mut oversized = MODEL_SETTINGS.as_bytes().to_vec();
        oversized.resize(MAX_CONFIG_BYTES as usize + 1, b' ');
        let p = write_3mf(
            "oversized-model-settings.3mf",
            &[
                ("Metadata/slice_info.config", EMPTY_SLICE_INFO.as_bytes()),
                ("Metadata/model_settings.config", &oversized),
            ],
        );
        let d = parse(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.plate_count, None);
    }

    #[test]
    fn parses_full_bambu_3mf() {
        let p = write_3mf(
            "full.3mf",
            &[
                ("3D/3dmodel.model", MODEL_XML.as_bytes()),
                ("Metadata/slice_info.config", SLICE_INFO.as_bytes()),
                (
                    "Metadata/project_settings.config",
                    PROJECT_SETTINGS.as_bytes(),
                ),
                ("Metadata/plate_1.png", &fake_png(512, 512)),
                ("Metadata/plate_1_small.png", &fake_png(64, 64)),
            ],
        );

        let d = parse(&p).unwrap();
        assert_eq!(d.format, "3mf-bambu");
        assert_eq!(d.plate_count, Some(1));
        assert_eq!(d.print_time_seconds, Some(3600));
        assert_eq!(d.filament_grams, Some(12.5));
        assert_eq!(d.filament_types, vec!["PLA".to_string()]);
        assert_eq!(d.nozzle_diameter, Some(0.4));
        assert_eq!(d.layer_height, Some(0.2));
        assert_eq!(d.triangle_count, Some(1));

        let (min, max) = d.bbox.unwrap();
        assert_eq!(min, [-3.0, 0.0, 0.0]);
        assert_eq!(max, [10.0, 20.0, 8.0]);

        // Largest PNG (512x512) wins over the small one.
        let thumb = d.thumbnail_png.unwrap();
        assert_eq!(png_dimensions(&thumb), Some((512, 512)));

        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn parses_plain_3mf_mesh_only() {
        let p = write_3mf("plain.3mf", &[("3D/3dmodel.model", MODEL_XML.as_bytes())]);
        let d = parse(&p).unwrap();
        assert_eq!(d.format, "3mf");
        assert_eq!(d.triangle_count, Some(1));
        assert!(d.bbox.is_some());
        assert!(d.thumbnail_png.is_none());
        assert!(d.print_time_seconds.is_none());
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn detects_orca_flavor() {
        let orca = SLICE_INFO.replace("BambuStudio", "OrcaSlicer");
        let p = write_3mf(
            "orca.3mf",
            &[
                ("3D/3dmodel.model", MODEL_XML.as_bytes()),
                ("Metadata/slice_info.config", orca.as_bytes()),
            ],
        );
        let d = parse(&p).unwrap();
        assert_eq!(d.format, "3mf-orca");
        std::fs::remove_file(&p).ok();
    }

    /// A few KB of deflate can expand to gigabytes. Entries past the caps are
    /// skipped instead of being inflated into memory during a scan.
    #[test]
    fn oversized_entries_are_skipped_not_inflated() {
        let mut huge_png = fake_png(4096, 4096);
        huge_png.resize(MAX_THUMBNAIL_BYTES as usize + 1024, 0);
        let huge_config = vec![b' '; MAX_CONFIG_BYTES as usize + 1024];
        let p = write_3mf(
            "bomb.3mf",
            &[
                ("3D/3dmodel.model", MODEL_XML.as_bytes()),
                ("Metadata/slice_info.config", &huge_config),
                ("Metadata/plate_1.png", &huge_png),
                ("Metadata/plate_1_small.png", &fake_png(64, 64)),
            ],
        );
        assert!(
            std::fs::metadata(&p).unwrap().len() < 1024 * 1024,
            "the archive itself stays tiny"
        );

        let d = parse(&p).unwrap();
        // The oversized preview is passed over for the one that fits.
        let thumb = d.thumbnail_png.expect("the small preview is still usable");
        assert_eq!(png_dimensions(&thumb), Some((64, 64)));
        assert_eq!(
            read_thumbnail(&p).unwrap().map(|t| t.len()),
            Some(thumb.len())
        );
        // The oversized config is ignored; the rest of the file still parses.
        assert_eq!(d.plate_count, None);
        assert_eq!(d.triangle_count, Some(1));

        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn entry_reads_stop_at_the_limit() {
        let p = write_3mf("limit.3mf", &[("3D/3dmodel.model", MODEL_XML.as_bytes())]);
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&p).unwrap()).unwrap();
        let len = MODEL_XML.len() as u64;
        assert!(read_entry_bytes(&mut zip, "3D/3dmodel.model", len).is_some());
        assert!(read_entry_bytes(&mut zip, "3D/3dmodel.model", len - 1).is_none());
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn errors_on_non_zip() {
        let mut p = std::env::temp_dir();
        p.push(format!("catwalk-3mf-bad-{}.3mf", std::process::id()));
        std::fs::write(&p, b"not a zip").unwrap();
        assert!(parse(&p).is_err());
        std::fs::remove_file(&p).ok();
    }

    /// Bambu Studio and OrcaSlicer keep the meshes outside the root document
    /// and place them through components and build items.
    #[test]
    fn mesh_stats_follow_the_build_into_other_parts() {
        let root = r#"<?xml version="1.0"?>
<model unit="millimeter" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
 <resources>
  <object id="2" type="model">
   <components>
    <component p:path="/3D/Objects/object_1.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 100 0 0"/>
   </components>
  </object>
 </resources>
 <build>
  <item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 50 0"/>
  <item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 90 0"/>
 </build>
</model>"#;
        let p = write_3mf(
            "production.3mf",
            &[
                ("3D/3dmodel.model", root.as_bytes()),
                ("3D/Objects/object_1.model", MODEL_XML.as_bytes()),
                ("Metadata/slice_info.config", SLICE_INFO.as_bytes()),
            ],
        );

        let d = parse(&p).unwrap();
        assert_eq!(d.format, "3mf-bambu");
        assert_eq!(d.plate_count, Some(1));
        assert_eq!(d.triangle_count, Some(2));
        let (min, max) = d.bbox.unwrap();
        assert_eq!(min, [97.0, 50.0, 0.0]);
        assert_eq!(max, [110.0, 110.0, 8.0]);

        std::fs::remove_file(&p).ok();
    }
}
