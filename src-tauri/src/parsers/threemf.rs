//! 3MF parser.
//!
//! A 3MF is a ZIP container. We pull three things out of it:
//!   1. An embedded preview PNG (slicers render one when saving a project).
//!   2. Slicer-specific print metadata (print time, filament weight/type, plate
//!      count, nozzle/layer settings) from the slicer config files.
//!   3. Mesh stats (bounding box, triangle count) from `3D/3dmodel.model`.
//!
//! Everything is best-effort: a plain (non-slicer) 3MF still yields mesh stats,
//! and a malformed sub-document is skipped rather than failing the whole parse.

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
const MAX_MODEL_DOC_BYTES: u64 = 512 * 1024 * 1024;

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
    /// `(min_xyz, max_xyz)` in model units (millimeters).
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

    if let Some(xml) = read_entry_str(
        &mut zip,
        &names,
        "Metadata/slice_info.config",
        MAX_CONFIG_BYTES,
    ) {
        parse_slice_info(&xml, &mut data);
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
        if let Some(xml) = read_entry_str(&mut zip, &names, &model_name, MAX_MODEL_DOC_BYTES) {
            parse_model_mesh(&xml, &mut data);
        }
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
/// filament types.
fn parse_slice_info(xml: &str, data: &mut ThreeMfData) {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut plate_count = 0i64;
    let mut total_seconds = 0i64;
    let mut total_grams = 0f64;
    let mut saw_time = false;
    let mut saw_weight = false;
    let mut filaments: Vec<String> = Vec::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let tag = e.name();
                let tag = tag.as_ref();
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
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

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

/// Stream the model document, accumulating the bounding box over all `<vertex>`
/// elements and counting `<triangle>` elements.
fn parse_model_mesh(xml: &str, data: &mut ThreeMfData) {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut saw_vertex = false;
    let mut triangles = 0i64;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.name().as_ref() {
                "vertex" => {
                    let mut xyz = [0f64; 3];
                    for attr in e.attributes().flatten() {
                        let val = attr
                            .normalized_value(XmlVersion::Implicit1_0)
                            .unwrap_or_default();
                        let parsed = val.parse::<f64>().ok();
                        match attr.key.as_ref() {
                            "x" => xyz[0] = parsed.unwrap_or(0.0),
                            "y" => xyz[1] = parsed.unwrap_or(0.0),
                            "z" => xyz[2] = parsed.unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    for i in 0..3 {
                        if xyz[i] < min[i] {
                            min[i] = xyz[i];
                        }
                        if xyz[i] > max[i] {
                            max[i] = xyz[i];
                        }
                    }
                    saw_vertex = true;
                }
                "triangle" => triangles += 1,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if saw_vertex {
        data.bbox = Some((min, max));
    }
    if triangles > 0 {
        data.triangle_count = Some(triangles);
    }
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
}
