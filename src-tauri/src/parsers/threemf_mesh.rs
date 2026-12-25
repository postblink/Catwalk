//! Mesh statistics (triangle count, bounding box) for a 3MF package.
//!
//! What gets printed is described by the root model document's `<build>`: each
//! `<item>` places one object, and an object is either a mesh or a list of
//! `<component>`s that place further objects. With the 3MF production extension
//! (Bambu Studio, OrcaSlicer) a component or item can carry a `p:path` naming
//! another model part of the package (`3D/Objects/*.model`), which is where the
//! meshes of such files live.
//!
//! The statistics follow the build: every item is resolved through its
//! components, the transforms along the way are composed, the triangle count is
//! summed per placed instance (an object placed twice counts twice) and the
//! bounding box is taken over the placed vertices, so it is in build
//! coordinates. A document without build items falls back to every mesh of the
//! root document, untransformed.
//!
//! The box is in millimeters. Every model part states the unit of its own
//! vertices and transforms in the `unit` attribute of its `<model>`, and each
//! is converted on the way: a package in inches, or one that mixes units
//! between parts, comes out the same as its millimeter equivalent.
//!
//! Model parts are parsed as a stream straight from the archive and are never
//! held in memory as text. Each object keeps its triangle count and local
//! bounding box; its vertices are kept as well while the package stays within
//! [`Limits::exact_vertices`], which makes the box exact under rotation. Past
//! that budget an instance contributes the transformed corners of its local
//! box instead, which still encloses the mesh but can be loose when rotated.
//!
//! Everything here is bounded, because every file of a library is parsed during
//! a scan and a 3MF is an untrusted ZIP. Going over a bound, or failing to
//! resolve a reference, yields no statistics rather than partial ones.

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek};
use std::rc::Rc;

/// Row-major 4x3 affine transform as written in a 3MF `transform` attribute:
/// `m00 m01 m02 m10 m11 m12 m20 m21 m22 m30 m31 m32`. Points are row vectors,
/// so `x' = x*m00 + y*m10 + z*m20 + m30`.
type Affine = [f64; 12];

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// Bounds on the work done for one package. Also used as the running budget.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Inflated size of a single model part.
    part_bytes: u64,
    /// Inflated size of all model parts read for one package.
    total_bytes: u64,
    /// Vertices kept in memory for an exact bounding box (24 bytes each).
    exact_vertices: usize,
    /// Objects, components and build items across all parts.
    nodes: usize,
    /// Object instances placed while resolving the build.
    instances: usize,
    /// Kept vertices transformed while resolving the build.
    point_transforms: u64,
    /// Nesting depth of components.
    depth: usize,
}

impl Limits {
    const DEFAULT: Limits = Limits {
        part_bytes: 512 * 1024 * 1024,
        total_bytes: 1024 * 1024 * 1024,
        exact_vertices: 2_000_000,
        nodes: 1_000_000,
        instances: 1_000_000,
        point_transforms: 50_000_000,
        depth: 32,
    };
}

/// Why a package yielded no statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    /// A model part, or all of them together, inflates past the size limit.
    TooLarge,
    /// More objects, components or instances than the limits allow.
    TooComplex,
    /// Components are nested deeper than the limit.
    TooDeep,
    /// An object contains itself through its components.
    Cycle,
    /// A `p:path` names a part that is not in the package.
    MissingPart,
    /// An item or component names an object that does not exist.
    MissingObject,
    /// A `transform` attribute is not twelve finite numbers.
    BadTransform,
    /// The archive entry could not be opened.
    Unreadable,
}

/// Result of [`mesh_stats`]. Both fields are `None` when nothing could be
/// determined.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct MeshStats {
    /// `(min_xyz, max_xyz)` in build coordinates, in millimeters.
    pub(super) bbox: Option<([f64; 3], [f64; 3])>,
    pub(super) triangle_count: Option<i64>,
}

/// Compute the mesh statistics of the package whose root model document is the
/// archive entry `root`. `names` are the entry names as stored in the archive.
pub(super) fn mesh_stats<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    names: &[String],
    root: &str,
) -> MeshStats {
    match resolve(zip, names, root, Limits::DEFAULT) {
        Ok(stats) => stats,
        Err(reason) => {
            tracing::warn!("no mesh stats for 3mf model {root}: {reason:?}");
            MeshStats::default()
        }
    }
}

fn resolve<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    names: &[String],
    root: &str,
    limits: Limits,
) -> Result<MeshStats, Reason> {
    let mut resolver = Resolver {
        zip,
        names,
        limits,
        left: limits,
        parts: Vec::new(),
        index: HashMap::new(),
        total: Total::default(),
    };
    let root = resolver.part(root)?;
    let doc = Rc::clone(&resolver.parts[root]);
    match doc.build.as_deref() {
        Some(items) if !items.is_empty() => {
            let mut stack = Vec::new();
            for item in items {
                resolver.place(root, item, &IDENTITY, &mut stack)?;
            }
        }
        // No build to follow: every mesh of the root document, as stored.
        _ => {
            let transform = from_unit(IDENTITY, doc.mm_per_unit);
            for object in doc.objects.values() {
                resolver
                    .total
                    .add(&object.mesh, &transform, &mut resolver.left);
            }
        }
    }
    Ok(resolver.total.finish())
}

/// A reference to an object: a build `<item>` or a `<component>`.
#[derive(Debug)]
struct Placement {
    /// Part holding the object (`p:path`); `None` for the referring part.
    path: Option<String>,
    object_id: String,
    /// `None` if the attribute was present but malformed.
    transform: Option<Affine>,
}

#[derive(Debug, Default)]
struct Object {
    mesh: Mesh,
    components: Vec<Placement>,
}

#[derive(Debug)]
struct Mesh {
    triangles: i64,
    /// Local bounding box; `None` without vertices.
    bounds: Option<Bounds>,
    /// The vertices themselves, while the package is within its budget.
    points: Option<Vec<[f64; 3]>>,
}

impl Default for Mesh {
    fn default() -> Self {
        Mesh {
            triangles: 0,
            bounds: None,
            points: Some(Vec::new()),
        }
    }
}

impl Mesh {
    fn add_vertex(&mut self, p: [f64; 3], left: &mut Limits) {
        match &mut self.bounds {
            Some(bounds) => bounds.include(p),
            None => self.bounds = Some(Bounds { min: p, max: p }),
        }
        if let Some(points) = &mut self.points {
            if left.exact_vertices == 0 {
                // Over budget: this object falls back to its local box, and
                // what it held is handed back for the objects that follow.
                left.exact_vertices = points.len();
                self.points = None;
            } else {
                left.exact_vertices -= 1;
                points.push(p);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: [f64; 3],
    max: [f64; 3],
}

impl Bounds {
    fn include(&mut self, p: [f64; 3]) {
        for (i, &v) in p.iter().enumerate() {
            self.min[i] = self.min[i].min(v);
            self.max[i] = self.max[i].max(v);
        }
    }

    fn corners(&self) -> [[f64; 3]; 8] {
        let pick = |i: usize, axis: usize| {
            if i >> axis & 1 == 0 {
                self.min[axis]
            } else {
                self.max[axis]
            }
        };
        std::array::from_fn(|i| [pick(i, 0), pick(i, 1), pick(i, 2)])
    }
}

/// One parsed model part.
#[derive(Debug)]
struct Part {
    /// Length in millimeters of the unit the part's vertices and transforms
    /// are written in.
    mm_per_unit: f64,
    objects: HashMap<String, Object>,
    /// Build items; `None` if the part has no `<build>`.
    build: Option<Vec<Placement>>,
}

impl Default for Part {
    fn default() -> Self {
        Part {
            mm_per_unit: 1.0,
            objects: HashMap::new(),
            build: None,
        }
    }
}

/// Running totals over the placed instances.
#[derive(Debug, Default)]
struct Total {
    triangles: i64,
    bounds: Option<Bounds>,
    /// A placed vertex was not finite (the transforms overflowed), so the
    /// extent is unknown.
    unbounded: bool,
}

impl Total {
    fn add(&mut self, mesh: &Mesh, transform: &Affine, left: &mut Limits) {
        self.triangles = self.triangles.saturating_add(mesh.triangles);
        let Some(local) = &mesh.bounds else {
            return;
        };
        match &mesh.points {
            // A box stays a box under scaling and translation, so its corners
            // are already exact and the vertices need not be visited.
            Some(points)
                if !is_axis_aligned(transform) && left.point_transforms >= points.len() as u64 =>
            {
                left.point_transforms -= points.len() as u64;
                for p in points {
                    self.include(apply(transform, *p));
                }
            }
            _ => {
                for corner in local.corners() {
                    self.include(apply(transform, corner));
                }
            }
        }
    }

    fn include(&mut self, p: [f64; 3]) {
        if !p.iter().all(|v| v.is_finite()) {
            self.unbounded = true;
            return;
        }
        match &mut self.bounds {
            Some(bounds) => bounds.include(p),
            None => self.bounds = Some(Bounds { min: p, max: p }),
        }
    }

    fn finish(self) -> MeshStats {
        MeshStats {
            bbox: self
                .bounds
                .filter(|_| !self.unbounded)
                .map(|b| (b.min, b.max)),
            triangle_count: (self.triangles > 0).then_some(self.triangles),
        }
    }
}

struct Resolver<'a, R> {
    zip: &'a mut zip::ZipArchive<R>,
    names: &'a [String],
    limits: Limits,
    /// What is left of `limits`.
    left: Limits,
    parts: Vec<Rc<Part>>,
    /// Archive entry name to position in `parts`.
    index: HashMap<String, usize>,
    total: Total,
}

impl<R: Read + Seek> Resolver<'_, R> {
    /// Place the object `placement` refers to, and everything below it.
    /// `part` is the part the reference was read from, `parent` the transform
    /// of the referring object into build coordinates. Transforms are kept in
    /// millimeters on both sides.
    fn place(
        &mut self,
        part: usize,
        placement: &Placement,
        parent: &Affine,
        stack: &mut Vec<(usize, String)>,
    ) -> Result<(), Reason> {
        let mut local = placement.transform.ok_or(Reason::BadTransform)?;
        // The offset is written in the unit of the part holding the reference.
        for v in &mut local[9..] {
            *v *= self.parts[part].mm_per_unit;
        }
        let transform = compose(&local, parent);
        let part = match &placement.path {
            Some(path) => self.part(path)?,
            None => part,
        };
        let id = &placement.object_id;
        if stack.iter().any(|(p, i)| *p == part && i == id) {
            return Err(Reason::Cycle);
        }
        if stack.len() >= self.limits.depth {
            return Err(Reason::TooDeep);
        }
        self.left.instances = self
            .left
            .instances
            .checked_sub(1)
            .ok_or(Reason::TooComplex)?;

        let doc = Rc::clone(&self.parts[part]);
        let object = doc.objects.get(id).ok_or(Reason::MissingObject)?;
        self.total.add(
            &object.mesh,
            &from_unit(transform, doc.mm_per_unit),
            &mut self.left,
        );

        stack.push((part, id.clone()));
        for component in &object.components {
            self.place(part, component, &transform, stack)?;
        }
        stack.pop();
        Ok(())
    }

    /// Position in `parts` of the part at `path`, reading it on first use.
    ///
    /// Part names in a package start with `/`, archive entries do not. The
    /// entry is matched exactly if possible and ignoring ASCII case otherwise.
    fn part(&mut self, path: &str) -> Result<usize, Reason> {
        let wanted = path.trim_start_matches('/');
        let names = self.names;
        let name = names
            .iter()
            .find(|n| n.as_str() == wanted)
            .or_else(|| names.iter().find(|n| n.eq_ignore_ascii_case(wanted)))
            .ok_or(Reason::MissingPart)?;
        if let Some(&position) = self.index.get(name) {
            return Ok(position);
        }
        let part = self.read_part(name)?;
        self.parts.push(Rc::new(part));
        self.index.insert(name.clone(), self.parts.len() - 1);
        Ok(self.parts.len() - 1)
    }

    /// Stream one model part out of the archive, charging what it inflates to
    /// against the per-part and per-package size limits.
    fn read_part(&mut self, name: &str) -> Result<Part, Reason> {
        let cap = self.limits.part_bytes.min(self.left.total_bytes);
        let entry = self.zip.by_name(name).map_err(|_| Reason::Unreadable)?;
        // The recorded size is only a hint (it can be wrong or forged): it is
        // good for an early exit, but the limit is enforced on the bytes read.
        if entry.size() > cap {
            return Err(Reason::TooLarge);
        }
        let mut reader = BufReader::new(entry.take(cap.saturating_add(1)));
        let part = parse_part(&mut reader, &mut self.left)?;
        let read = cap.saturating_add(1) - reader.get_ref().limit();
        if read > cap {
            return Err(Reason::TooLarge);
        }
        self.left.total_bytes -= read;
        Ok(part)
    }
}

/// Parse one model part. Like the rest of the 3MF parser this is best-effort:
/// reading stops at the first XML or I/O error and what was read so far is
/// used.
fn parse_part(source: impl BufRead, left: &mut Limits) -> Result<Part, Reason> {
    let mut reader = Reader::from_reader(source);
    let mut part = Part::default();
    // The object being read, and whether we are inside its `<mesh>`.
    let mut object: Option<(String, Object)> = None;
    let mut in_mesh = false;
    let mut in_build = false;
    // True until the first element, the part's own `<model>`, has been read.
    let mut first_element = true;

    let mut buf = Vec::new();
    loop {
        let (e, empty) = match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => (e, false),
            Ok(Event::Empty(e)) => (e, true),
            Ok(Event::End(e)) => {
                match e.local_name().as_ref() {
                    "object" => {
                        if let Some((id, done)) = object.take() {
                            part.objects.entry(id).or_insert(done);
                        }
                        in_mesh = false;
                    }
                    "mesh" => in_mesh = false,
                    "build" => in_build = false,
                    _ => {}
                }
                buf.clear();
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {
                buf.clear();
                continue;
            }
        };
        match e.local_name().as_ref() {
            "vertex" if in_mesh => {
                if let Some((_, object)) = &mut object {
                    object.mesh.add_vertex(vertex(&e), left);
                }
            }
            "triangle" if in_mesh => {
                if let Some((_, object)) = &mut object {
                    object.mesh.triangles += 1;
                }
            }
            "mesh" => in_mesh = !empty && object.is_some(),
            // The first element states the unit of the part. A `<model>` after
            // it is some extension's element.
            "model" if first_element => part.mm_per_unit = part_unit(&e),
            "object" => {
                left.nodes = left.nodes.checked_sub(1).ok_or(Reason::TooComplex)?;
                let id = attribute(&e, "id").unwrap_or_default();
                if empty {
                    part.objects.entry(id).or_default();
                } else {
                    object = Some((id, Object::default()));
                }
            }
            "component" => {
                if let Some((_, object)) = &mut object {
                    left.nodes = left.nodes.checked_sub(1).ok_or(Reason::TooComplex)?;
                    object.components.push(placement(&e));
                }
            }
            "build" => {
                in_build = !empty;
                part.build.get_or_insert_with(Vec::new);
            }
            "item" if in_build => {
                left.nodes = left.nodes.checked_sub(1).ok_or(Reason::TooComplex)?;
                part.build.get_or_insert_with(Vec::new).push(placement(&e));
            }
            _ => {}
        }
        first_element = false;
        buf.clear();
    }
    // A document cut off inside an object still counts what was read of it.
    if let Some((id, unfinished)) = object {
        part.objects.entry(id).or_insert(unfinished);
    }
    Ok(part)
}

/// Value of the attribute whose local name is `name` (so `path` also matches
/// the production extension's `p:path`).
fn attribute(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|attr| attr.key.local_name().as_ref() == name)
        .map(|attr| {
            attr.normalized_value(XmlVersion::Implicit1_0)
                .unwrap_or_default()
                .into_owned()
        })
}

fn placement(e: &BytesStart) -> Placement {
    Placement {
        path: attribute(e, "path"),
        object_id: attribute(e, "objectid").unwrap_or_default(),
        transform: match attribute(e, "transform") {
            Some(text) => parse_transform(&text),
            None => Some(IDENTITY),
        },
    }
}

/// Coordinates of a `<vertex>`. A missing or unparsable coordinate is 0.
fn vertex(e: &BytesStart) -> [f64; 3] {
    let mut xyz = [0f64; 3];
    for attr in e.attributes().flatten() {
        let axis = match attr.key.as_ref() {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => continue,
        };
        xyz[axis] = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
    }
    xyz
}

fn parse_transform(text: &str) -> Option<Affine> {
    let mut m = [0f64; 12];
    let mut values = text.split_ascii_whitespace();
    for slot in &mut m {
        *slot = values
            .next()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())?;
    }
    values.next().is_none().then_some(m)
}

/// Millimeters per unit of the part whose `<model>` element is `e`.
///
/// Only the attribute called exactly `unit` states it. With a prefix it is an
/// extension's own attribute (`vendor:unit`) or the declaration of a namespace
/// prefix that happens to be called `unit` (`xmlns:unit`), neither of which
/// says anything about the unit.
fn part_unit(e: &BytesStart) -> f64 {
    e.attributes()
        .flatten()
        .find(|attr| attr.key.as_ref() == "unit")
        .and_then(|attr| attr.normalized_value(XmlVersion::Implicit1_0).ok())
        .map_or(1.0, |unit| mm_per_unit(&unit))
}

/// Millimeters per `unit`, a 3MF `ST_Unit`. Anything else is read as the
/// default, millimeter.
fn mm_per_unit(unit: &str) -> f64 {
    match unit {
        "micron" => 0.001,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        _ => 1.0,
    }
}

/// `m`, taking points in a unit of `mm_per_unit` millimeters instead of in
/// millimeters.
fn from_unit(mut m: Affine, mm_per_unit: f64) -> Affine {
    for v in &mut m[..9] {
        *v *= mm_per_unit;
    }
    m
}

fn apply(m: &Affine, p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|j| p[0] * m[j] + p[1] * m[3 + j] + p[2] * m[6 + j] + m[9 + j])
}

/// The transform that applies `first`, then `second`.
fn compose(first: &Affine, second: &Affine) -> Affine {
    let mut out = [0f64; 12];
    for row in 0..4 {
        for col in 0..3 {
            let mut v = (0..3)
                .map(|k| first[row * 3 + k] * second[k * 3 + col])
                .sum::<f64>();
            if row == 3 {
                v += second[9 + col];
            }
            out[row * 3 + col] = v;
        }
    }
    out
}

/// True if the transform only scales and translates, i.e. maps an axis-aligned
/// box to an axis-aligned box.
fn is_axis_aligned(m: &Affine) -> bool {
    [1, 2, 3, 5, 6, 7].iter().all(|&i| m[i] == 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    const ROOT: &str = "3D/3dmodel.model";

    type Archive = zip::ZipArchive<Cursor<Vec<u8>>>;

    /// Build a 3MF container in memory; returns it with its entry names.
    fn archive(entries: &[(&str, &str)]) -> (Archive, Vec<String>) {
        let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, text) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(text.as_bytes()).unwrap();
        }
        let zip = zip::ZipArchive::new(zw.finish().unwrap()).unwrap();
        let names = entries.iter().map(|(name, _)| name.to_string()).collect();
        (zip, names)
    }

    fn stats_with(entries: &[(&str, &str)], limits: Limits) -> Result<MeshStats, Reason> {
        let (mut zip, names) = archive(entries);
        resolve(&mut zip, &names, ROOT, limits)
    }

    fn stats(entries: &[(&str, &str)]) -> Result<MeshStats, Reason> {
        stats_with(entries, Limits::DEFAULT)
    }

    fn model(resources: &str, build: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
 <resources>{resources}</resources>
 {build}
</model>"#
        )
    }

    /// A mesh object: a box from the origin to `size`, 8 vertices, 12 triangles.
    fn box_object(id: u32, size: [f64; 3]) -> String {
        let mut vertices = String::new();
        for i in 0..8 {
            let at = |axis: usize| if i >> axis & 1 == 1 { size[axis] } else { 0.0 };
            vertices += &format!(r#"<vertex x="{}" y="{}" z="{}"/>"#, at(0), at(1), at(2));
        }
        let triangles = r#"<triangle v1="0" v2="1" v3="2"/>"#.repeat(12);
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh></object>"#
        )
    }

    /// A mesh object that is not a box: an octahedron with its six vertices one
    /// unit from the origin along the axes, 8 triangles.
    fn octahedron_object(id: u32) -> String {
        let mut vertices = String::new();
        for p in [
            [1, 0, 0],
            [-1, 0, 0],
            [0, 1, 0],
            [0, -1, 0],
            [0, 0, 1],
            [0, 0, -1],
        ] {
            vertices += &format!(r#"<vertex x="{}" y="{}" z="{}"/>"#, p[0], p[1], p[2]);
        }
        let triangles = r#"<triangle v1="0" v2="2" v3="4"/>"#.repeat(8);
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles></mesh></object>"#
        )
    }

    fn assert_bbox(stats: &MeshStats, min: [f64; 3], max: [f64; 3]) {
        let (got_min, got_max) = stats.bbox.expect("a bounding box");
        for i in 0..3 {
            assert!(
                (got_min[i] - min[i]).abs() < 1e-9 && (got_max[i] - max[i]).abs() < 1e-9,
                "bbox {got_min:?}..{got_max:?}, expected {min:?}..{max:?}"
            );
        }
    }

    /// The layout Bambu Studio and OrcaSlicer write: the root document only
    /// holds components and the build, the meshes are in other parts.
    #[test]
    fn production_extension_meshes_in_other_parts() {
        let root = model(
            r#"
  <object id="2" type="model">
   <components>
    <component p:path="/3D/Objects/a.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 100 0 0"/>
   </components>
  </object>
  <object id="4" type="model">
   <components>
    <component p:path="/3D/objects/B.model" objectid="1" transform="0 1 0 -1 0 0 0 0 1 50 50 0"/>
   </components>
  </object>"#,
            r#"<build>
  <item objectid="2" transform="1 0 0 0 1 0 0 0 1 10 20 0"/>
  <item objectid="4" transform="1 0 0 0 1 0 0 0 1 0 0 3"/>
 </build>"#,
        );
        let a = model(&box_object(1, [10.0, 20.0, 5.0]), "");
        let b = model(&box_object(1, [4.0, 2.0, 1.0]), "");
        let s = stats(&[
            (ROOT, &root),
            ("3D/Objects/a.model", &a),
            ("3D/Objects/b.model", &b),
        ])
        .unwrap();

        assert_eq!(s.triangle_count, Some(24));
        // a: moved by (100, 0, 0), then by (10, 20, 0).
        // b: turned a quarter around Z (x' = -y, y' = x), moved by (50, 50, 0),
        //    then by (0, 0, 3): x 48..50, y 50..54, z 3..4.
        assert_bbox(&s, [48.0, 20.0, 0.0], [120.0, 54.0, 5.0]);
    }

    #[test]
    fn build_item_can_name_another_part() {
        let root = model(
            "",
            r#"<build><item p:path="/3D/Objects/a.model" objectid="7" transform="1 0 0 0 1 0 0 0 1 0 0 5"/></build>"#,
        );
        let a = model(&box_object(7, [1.0, 2.0, 3.0]), "");
        let s = stats(&[(ROOT, &root), ("3D/Objects/a.model", &a)]).unwrap();
        assert_eq!(s.triangle_count, Some(12));
        assert_bbox(&s, [0.0, 0.0, 5.0], [1.0, 2.0, 8.0]);
    }

    #[test]
    fn object_placed_twice_counts_twice() {
        let root = model(
            &box_object(1, [10.0, 10.0, 10.0]),
            r#"<build>
  <item objectid="1"/>
  <item objectid="1" transform="1 0 0 0 1 0 0 0 1 30 0 0"/>
 </build>"#,
        );
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_eq!(s.triangle_count, Some(24));
        assert_bbox(&s, [0.0, 0.0, 0.0], [40.0, 10.0, 10.0]);
    }

    #[test]
    fn build_item_transform_moves_the_bbox() {
        let root = model(
            &box_object(1, [10.0, 20.0, 5.0]),
            r#"<build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 100 50 2"/></build>"#,
        );
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_eq!(s.triangle_count, Some(12));
        assert_bbox(&s, [100.0, 50.0, 2.0], [110.0, 70.0, 7.0]);
    }

    /// Scale, then move, then move again: the order of composition matters.
    #[test]
    fn nested_components_compose_their_transforms() {
        let resources = format!(
            r#"{}
  <object id="2"><components>
   <component objectid="1" transform="2 0 0 0 2 0 0 0 2 1 1 1"/>
  </components></object>
  <object id="3"><components>
   <component objectid="2" transform="1 0 0 0 1 0 0 0 1 10 0 0"/>
   <component objectid="1"/>
  </components></object>"#,
            box_object(1, [1.0, 1.0, 1.0])
        );
        let root = model(
            &resources,
            r#"<build><item objectid="3" transform="3 0 0 0 3 0 0 0 3 0 0 100"/></build>"#,
        );
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_eq!(s.triangle_count, Some(24));
        // Through object 2: ((p * 2 + 1) + (10, 0, 0)) * 3 + (0, 0, 100)
        //   = x 33..39, y 3..9, z 103..109.
        // Directly: p * 3 + (0, 0, 100) = x 0..3, y 0..3, z 100..103.
        assert_bbox(&s, [0.0, 0.0, 100.0], [39.0, 9.0, 109.0]);
    }

    #[test]
    fn without_build_items_every_root_mesh_counts_untransformed() {
        let resources = format!(
            "{}{}",
            box_object(1, [10.0, 20.0, 5.0]),
            box_object(2, [1.0, 1.0, 30.0])
        );
        for build in ["", "<build/>", "<build></build>"] {
            let root = model(&resources, build);
            let s = stats(&[(ROOT, &root)]).unwrap();
            assert_eq!(s.triangle_count, Some(24));
            assert_bbox(&s, [0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        }
    }

    #[test]
    fn rotated_mesh_gets_an_exact_bbox_while_vertices_fit_the_budget() {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let root = model(
            &octahedron_object(1),
            &format!(
                r#"<build><item objectid="1" transform="{h} {h} 0 -{h} {h} 0 0 0 1 0 0 0"/></build>"#
            ),
        );
        // A turn of 45 degrees around Z puts the four equatorial
        // vertices on the diagonals.
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_eq!(s.triangle_count, Some(8));
        assert_bbox(&s, [-h, -h, -1.0], [h, h, 1.0]);

        // Without vertices to go by, the corners of the local box are placed
        // instead: still enclosing, but loose.
        let limits = Limits {
            exact_vertices: 0,
            ..Limits::DEFAULT
        };
        let s = stats_with(&[(ROOT, &root)], limits).unwrap();
        assert_eq!(s.triangle_count, Some(8));
        assert_bbox(&s, [-2.0 * h, -2.0 * h, -1.0], [2.0 * h, 2.0 * h, 1.0]);
    }

    #[test]
    fn missing_part_yields_no_stats() {
        let root = model(
            r#"<object id="2"><components>
   <component p:path="/3D/Objects/gone.model" objectid="1"/>
  </components></object>"#,
            r#"<build><item objectid="2"/></build>"#,
        );
        assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::MissingPart));

        let (mut zip, names) = archive(&[(ROOT, &root)]);
        assert_eq!(mesh_stats(&mut zip, &names, ROOT), MeshStats::default());
    }

    #[test]
    fn missing_object_yields_no_stats() {
        let root = model(
            &box_object(1, [1.0, 1.0, 1.0]),
            r#"<build><item objectid="1"/><item objectid="9"/></build>"#,
        );
        assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::MissingObject));
    }

    #[test]
    fn malformed_transform_yields_no_stats() {
        for transform in ["1 0 0 0 1 0 0 0 1 0 0", "1 0 0 0 1 0 0 0 1 0 0 nan", "x"] {
            let root = model(
                &box_object(1, [1.0, 1.0, 1.0]),
                &format!(r#"<build><item objectid="1" transform="{transform}"/></build>"#),
            );
            assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::BadTransform));
        }
    }

    #[test]
    fn component_cycle_is_detected() {
        let root = model(
            r#"<object id="1"><components><component objectid="2"/></components></object>
  <object id="2"><components><component objectid="1"/></components></object>"#,
            r#"<build><item objectid="1"/></build>"#,
        );
        assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::Cycle));

        // Across parts as well.
        let root = model(
            r#"<object id="1"><components><component p:path="/3D/Objects/a.model" objectid="1"/></components></object>"#,
            r#"<build><item objectid="1"/></build>"#,
        );
        let a = model(
            r#"<object id="1"><components><component p:path="/3D/3dmodel.model" objectid="1"/></components></object>"#,
            "",
        );
        assert_eq!(
            stats(&[(ROOT, &root), ("3D/Objects/a.model", &a)]),
            Err(Reason::Cycle)
        );
    }

    #[test]
    fn nesting_and_fan_out_are_bounded() {
        // A chain of 40 objects, each a component of the next.
        let mut resources = box_object(1, [1.0, 1.0, 1.0]);
        for id in 2..=40 {
            resources += &format!(
                r#"<object id="{id}"><components><component objectid="{}"/></components></object>"#,
                id - 1
            );
        }
        let root = model(&resources, r#"<build><item objectid="40"/></build>"#);
        assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::TooDeep));

        // 20 levels that each place the level below twice: 2^20 boxes.
        let mut resources = box_object(1, [1.0, 1.0, 1.0]);
        for id in 2..=21 {
            let below = format!(r#"<component objectid="{}"/>"#, id - 1);
            resources +=
                &format!(r#"<object id="{id}"><components>{below}{below}</components></object>"#);
        }
        let root = model(&resources, r#"<build><item objectid="21"/></build>"#);
        assert_eq!(stats(&[(ROOT, &root)]), Err(Reason::TooComplex));

        let limits = Limits {
            nodes: 3,
            ..Limits::DEFAULT
        };
        assert_eq!(
            stats_with(&[(ROOT, &root)], limits),
            Err(Reason::TooComplex)
        );
    }

    #[test]
    fn oversized_part_yields_no_stats() {
        let root = model(
            r#"<object id="2"><components>
   <component p:path="/3D/Objects/a.model" objectid="1"/>
  </components></object>"#,
            r#"<build><item objectid="2"/></build>"#,
        );
        let a = model(&box_object(1, [1.0, 1.0, 1.0]), "");
        assert!(a.len() > root.len());
        let entries = [(ROOT, root.as_str()), ("3D/Objects/a.model", a.as_str())];
        let (root_len, a_len) = (root.len() as u64, a.len() as u64);

        // A part may be exactly as large as the limit, not a byte more.
        let fits = Limits {
            part_bytes: a_len,
            ..Limits::DEFAULT
        };
        assert_eq!(stats_with(&entries, fits).unwrap().triangle_count, Some(12));
        let part_too_large = Limits {
            part_bytes: a_len - 1,
            ..Limits::DEFAULT
        };
        assert_eq!(stats_with(&entries, part_too_large), Err(Reason::TooLarge));

        // The same goes for all parts of a package together.
        let fits = Limits {
            total_bytes: root_len + a_len,
            ..Limits::DEFAULT
        };
        assert_eq!(stats_with(&entries, fits).unwrap().triangle_count, Some(12));
        let total_too_large = Limits {
            total_bytes: root_len + a_len - 1,
            ..Limits::DEFAULT
        };
        assert_eq!(stats_with(&entries, total_too_large), Err(Reason::TooLarge));
    }

    /// The limit holds for what is actually inflated, whatever size the entry
    /// claims: the reader handed to the parser is cut off one byte past it.
    #[test]
    fn part_reads_stop_at_the_limit() {
        let a = model(&box_object(1, [1.0, 1.0, 1.0]), "");
        let (mut zip, names) = archive(&[(ROOT, &a)]);
        let limits = Limits {
            part_bytes: 64,
            ..Limits::DEFAULT
        };
        let mut entry = BufReader::new(zip.by_name(&names[0]).unwrap().take(limits.part_bytes + 1));
        let mut left = limits;
        parse_part(&mut entry, &mut left).unwrap();
        assert_eq!(entry.get_ref().limit(), 0, "read up to the cut-off");
        assert!(entry.fill_buf().unwrap().is_empty(), "and nothing after it");
    }

    #[test]
    fn vertices_outside_an_object_mesh_are_ignored() {
        let resources = format!(
            r#"<slicestack id="9"><slice ztop="1"><vertices><vertex x="500" y="500"/></vertices></slice></slicestack>{}"#,
            box_object(1, [1.0, 2.0, 3.0])
        );
        let root = model(&resources, r#"<build><item objectid="1"/></build>"#);
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_bbox(&s, [0.0, 0.0, 0.0], [1.0, 2.0, 3.0]);
    }

    fn in_unit(model: String, unit: &str) -> String {
        model.replace(r#"unit="millimeter""#, &format!(r#"unit="{unit}""#))
    }

    #[test]
    fn bbox_is_in_millimeters_whatever_the_unit() {
        let build = r#"<build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 1 0 0"/></build>"#;
        for (unit, mm) in [
            ("micron", 0.001),
            ("millimeter", 1.0),
            ("centimeter", 10.0),
            ("inch", 25.4),
            ("foot", 304.8),
            ("meter", 1000.0),
        ] {
            // A 1 x 2 x 3 box, one unit along X.
            let root = in_unit(model(&box_object(1, [1.0, 2.0, 3.0]), build), unit);
            let s = stats(&[(ROOT, &root)]).unwrap();
            assert_eq!(s.triangle_count, Some(12));
            assert_bbox(&s, [mm, 0.0, 0.0], [2.0 * mm, 2.0 * mm, 3.0 * mm]);

            // The same without a build to follow.
            let root = in_unit(model(&box_object(1, [1.0, 2.0, 3.0]), ""), unit);
            let s = stats(&[(ROOT, &root)]).unwrap();
            assert_bbox(&s, [0.0, 0.0, 0.0], [mm, 2.0 * mm, 3.0 * mm]);
        }

        // No unit at all is millimeters.
        let root =
            model(&box_object(1, [1.0, 2.0, 3.0]), build).replace(r#" unit="millimeter""#, "");
        assert_bbox(
            &stats(&[(ROOT, &root)]).unwrap(),
            [1.0, 0.0, 0.0],
            [2.0, 2.0, 3.0],
        );
    }

    /// Each part is read in its own unit: here the root is in millimeters and
    /// the part holding the mesh in inches.
    #[test]
    fn parts_in_different_units_are_converted_separately() {
        let root = model(
            "",
            r#"<build><item p:path="/3D/Objects/a.model" objectid="2" transform="1 0 0 0 1 0 0 0 1 5 0 0"/></build>"#,
        );
        let a = in_unit(
            model(
                &format!(
                    r#"{}<object id="2"><components>
   <component objectid="1" transform="2 0 0 0 1 0 0 0 1 1 0 0"/>
  </components></object>"#,
                    box_object(1, [1.0, 1.0, 1.0])
                ),
                "",
            ),
            "inch",
        );
        let s = stats(&[(ROOT, &root), ("3D/Objects/a.model", &a)]).unwrap();
        // An inch cube, doubled along X and moved an inch, then moved 5 mm.
        assert_bbox(&s, [30.4, 0.0, 0.0], [81.2, 25.4, 25.4]);

        // The other way around: an inch root placing a millimeter mesh.
        let root = in_unit(
            model(
                r#"<object id="2"><components>
   <component p:path="/3D/Objects/a.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 1 0 0"/>
  </components></object>"#,
                r#"<build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 2 0"/></build>"#,
            ),
            "inch",
        );
        let a = model(&box_object(1, [10.0, 10.0, 10.0]), "");
        let s = stats(&[(ROOT, &root), ("3D/Objects/a.model", &a)]).unwrap();
        assert_bbox(&s, [25.4, 50.8, 0.0], [35.4, 60.8, 10.0]);
    }

    /// Only the `unit` attribute of the part's own `<model>` states the unit.
    /// An extension may add an attribute or an element of the same name, and a
    /// namespace prefix may be called `unit`: a reader has to ignore all three.
    #[test]
    fn unit_lookalikes_from_extensions_are_ignored() {
        let cube = box_object(1, [1.0, 1.0, 1.0]);
        let build = r#"<build><item objectid="1"/></build>"#;
        let element = r#"<v:model unit="meter"/>"#;
        // The attributes that take the place of the unit on `<model>`, what
        // comes ahead of the cube, and the side of the cube in millimeters.
        for (attributes, resources, side) in [
            // An extension's own `unit`, ahead of the real one and without it.
            (
                r#"xmlns:v="urn:example:vendor" v:unit="inch" unit="millimeter""#,
                "",
                1.0,
            ),
            (r#"xmlns:v="urn:example:vendor" v:unit="inch""#, "", 1.0),
            // A namespace prefix called `unit`, declared ahead of the attribute.
            (r#"xmlns:unit="urn:example:vendor" unit="inch""#, "", 25.4),
            // An extension's element called `model`, with a unit of its own.
            (r#"xmlns:v="urn:example:vendor" unit="inch""#, element, 25.4),
            (r#"xmlns:v="urn:example:vendor""#, element, 1.0),
        ] {
            let root = model(&format!("{resources}{cube}"), build)
                .replace(r#"unit="millimeter""#, attributes);
            let s = stats(&[(ROOT, &root)]).unwrap();
            assert_bbox(&s, [0.0; 3], [side; 3]);
        }
    }

    /// Transforms that overflow place vertices at infinity: there is no box to
    /// report then, rather than one with infinite or missing sides.
    #[test]
    fn overflowing_transforms_yield_no_bbox() {
        let huge = "1e200 0 0 0 1e200 0 0 0 1e200 0 0 0";
        let resources = format!(
            r#"{}<object id="2"><components><component objectid="1" transform="{huge}"/></components></object>"#,
            box_object(1, [1.0, 2.0, 3.0])
        );
        let root = model(
            &resources,
            &format!(
                r#"<build><item objectid="1"/><item objectid="2" transform="{huge}"/></build>"#
            ),
        );
        let s = stats(&[(ROOT, &root)]).unwrap();
        assert_eq!(s.triangle_count, Some(24));
        assert_eq!(s.bbox, None);
    }

    #[test]
    fn transforms_compose_in_application_order() {
        let scale = [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0];
        let shift = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 5.0, 0.0, 0.0];
        let p = [1.0, 1.0, 1.0];
        assert_eq!(apply(&compose(&scale, &shift), p), [7.0, 2.0, 2.0]);
        assert_eq!(apply(&compose(&shift, &scale), p), [12.0, 2.0, 2.0]);
    }
}
