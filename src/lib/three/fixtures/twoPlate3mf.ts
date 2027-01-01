// @ts-ignore - three's bundled fflate ships no type declarations
import { zipSync, strToU8 } from "three/examples/jsm/libs/fflate.module.js";

const CORE = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const PRODUCTION = "http://schemas.microsoft.com/3dmanufacturing/production/2015/06";
const MODEL_REL = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
const RELS = "http://schemas.openxmlformats.org/package/2006/relationships";
const uuid = (n: number) => `10000000-0000-4000-8000-${String(n).padStart(12, "0")}`;

const tetrahedron = (paint: string) => `<mesh>
  <vertices>
    <vertex x="0" y="0" z="0"/><vertex x="2" y="0" z="0"/>
    <vertex x="0" y="2" z="0"/><vertex x="0" y="0" z="2"/>
  </vertices>
  <triangles>
    <triangle v1="0" v2="2" v3="1" paint_color="${paint}"/>
    <triangle v1="0" v2="1" v3="3" paint_color="${paint}"/>
    <triangle v1="0" v2="3" v3="2" paint_color="${paint}"/>
    <triangle v1="1" v2="2" v3="3" paint_color="${paint}"/>
  </triangles>
</mesh>`;

/** Original tetrahedra in a minimal OPC package with Bambu-style plate and paint metadata. */
export function twoPlate3mf(
  prefix = "p",
  editRoot = (xml: string) => xml,
  editSettings: (xml: string) => string | null = xml => xml,
  editParts = (xml: string) => xml,
): ArrayBuffer {
  const model = (body: string) => `<model unit="millimeter" xmlns="${CORE}"
  xmlns:${prefix}="${PRODUCTION}" requiredextensions="${prefix}">${body}</model>`;
  const files: Record<string, string> = {
    "[Content_Types].xml": `<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
      <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
      <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
      <Default Extension="config" ContentType="application/octet-stream"/>
    </Types>`,
    "_rels/.rels": `<Relationships xmlns="${RELS}">
      <Relationship Id="root" Target="/3D/3dmodel.model" Type="${MODEL_REL}"/>
    </Relationships>`,
    "3D/_rels/3dmodel.model.rels": `<Relationships xmlns="${RELS}">
      <Relationship Id="objects" Target="/3D/Objects/tetrahedra.model" Type="${MODEL_REL}"/>
    </Relationships>`,
    "3D/3dmodel.model": model(`<resources>
      <object id="1" type="model" ${prefix}:UUID="${uuid(1)}"><components>
        <component objectid="11" ${prefix}:UUID="${uuid(2)}" ${prefix}:path="/3D/Objects/tetrahedra.model"/>
      </components></object>
      <object id="2" type="model" ${prefix}:UUID="${uuid(3)}"><components>
        <component objectid="12" ${prefix}:UUID="${uuid(4)}" ${prefix}:path="/3D/Objects/tetrahedra.model"/>
      </components></object>
    </resources><build ${prefix}:UUID="${uuid(5)}">
      <item objectid="1" ${prefix}:UUID="${uuid(6)}"/>
      <item objectid="2" ${prefix}:UUID="${uuid(7)}" transform="1 0 0 0 1 0 0 0 1 260 0 0"/>
    </build>`),
    "3D/Objects/tetrahedra.model": model(`<resources>
      <object id="11" type="model" ${prefix}:UUID="${uuid(8)}">${tetrahedron("4")}</object>
      <object id="12" type="model" ${prefix}:UUID="${uuid(9)}">${tetrahedron("8")}</object>
    </resources><build ${prefix}:UUID="${uuid(10)}"/>`),
    // Plate metadata is deliberately stored in reverse order from the build items.
    "Metadata/model_settings.config": `<config>
      <plate><metadata key="plater_id" value="2"/><model_instance>
        <metadata key="object_id" value="2"/><metadata key="instance_id" value="0"/>
        <metadata key="identify_id" value="2"/>
      </model_instance></plate>
      <plate><metadata key="plater_id" value="1"/><model_instance>
        <metadata key="object_id" value="1"/><metadata key="instance_id" value="0"/>
        <metadata key="identify_id" value="1"/>
      </model_instance></plate>
    </config>`,
    "Metadata/slice_info.config": `<config>
      <plate><metadata key="index" value="1"/></plate>
      <plate><metadata key="index" value="2"/></plate>
    </config>`,
    "Metadata/project_settings.config": JSON.stringify({ filament_colour: ["#804020", "#4080C0"] }),
  };
  files["3D/3dmodel.model"] = editRoot(files["3D/3dmodel.model"]);
  const partsPath = "3D/Objects/tetrahedra.model";
  files[partsPath] = editParts(files[partsPath]);
  const settingsPath = "Metadata/model_settings.config";
  const settings = editSettings(files[settingsPath]);
  if (settings === null) delete files[settingsPath];
  else files[settingsPath] = settings;
  const zip: Uint8Array = zipSync(Object.fromEntries(
    Object.entries(files).map(([name, text]) => [name, strToU8(text)]),
  ), { mtime: new Date(2020, 0, 1) });
  return zip.buffer.slice(zip.byteOffset, zip.byteOffset + zip.byteLength) as ArrayBuffer;
}
