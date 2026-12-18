//! Read icons as resources, never load a downloaded program or unpack it to disk.
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use std::{
    fs::File,
    io::{BufReader, Cursor, Read},
    path::Path,
};
use zip::ZipArchive;

const MIB: u64 = 1024 * 1024;

#[cfg(any(not(target_os = "android"), test))]
pub(super) fn read(path: &Path) -> Option<RgbaImage> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    read_file(File::open(path).ok()?, path)
}

pub(super) fn read_file(mut file: File, path: &Path) -> Option<RgbaImage> {
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("exe") {
        // Installers usually append the payload after the PE resources.
        let mut bytes = Vec::new();
        file.by_ref().take(MIB).read_to_end(&mut bytes).ok()?;
        let icon = exe(&bytes);
        if icon.is_some() || bytes.len() < MIB as usize || !bytes.starts_with(b"MZ") {
            return icon;
        }
        file.take(15 * MIB).read_to_end(&mut bytes).ok()?;
        exe(&bytes)
    } else if ext.eq_ignore_ascii_case("apk") {
        apk(file)
    } else {
        None
    }
}

fn decode(bytes: &[u8], format: ImageFormat) -> Option<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * MIB);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn exe(bytes: &[u8]) -> Option<RgbaImage> {
    let resources = pelite::PeFile::from_bytes(bytes).ok()?.resources().ok()?;
    let (_, group) = resources.icons().next()?.ok()?;
    let entries = group.entries();
    if entries.is_empty() || entries.len() > 64 {
        return None;
    }
    // Validate the individual sizes before reconstructing the ICO directory.
    let mut size = 0;
    for entry in entries {
        let actual = group.image(entry.nId).ok()?.len();
        size += actual;
        if actual != entry.bytes_in_resource() as usize || size > 4 * MIB as usize {
            return None;
        }
    }
    let mut ico = Vec::with_capacity(size + 6 + entries.len() * 16);
    group.write(&mut ico).ok()?;
    decode(&ico, ImageFormat::Ico)
}

fn entry(zip: &mut ZipArchive<BufReader<File>>, name: &str, limit: u64) -> Option<Vec<u8>> {
    let file = zip.by_name(name).ok()?;
    if file.size() > limit || file.compressed_size() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn apk(file: File) -> Option<RgbaImage> {
    use apk_info_axml::{
        structs::{ResTableEntry, ResourceValue, ResourceValueType},
        ARSC, AXML,
    };
    let mut zip = ZipArchive::new(BufReader::new(file)).ok()?;
    let manifest = entry(&mut zip, "AndroidManifest.xml", MIB)?;
    let xml = AXML::new(&mut manifest.as_slice(), None).ok()?;
    let icon = xml.get_attribute_value("application", "icon", None)?;
    let id = u32::from_str_radix(icon.strip_prefix('@')?, 16).ok()?;
    let data = entry(&mut zip, "resources.arsc", 8 * MIB)?;
    let table = ARSC::new(&mut data.as_slice()).ok()?;
    let package = table.packages().find(|p| p.header.id == id >> 24)?;
    // Follow the manifest's exact resource ID, including in optimized APKs
    // with opaque filenames. Prefer the densest bitmap over adaptive XML.
    let (_, path, format) = package
        .resources
        .iter()
        .filter_map(|(config, types)| {
            let entry = types.get(&((id >> 16) as u8))?.find(id as u16)?;
            let value = match entry {
                ResTableEntry::Default(e) => &e.value,
                ResTableEntry::Compact(e) => &ResourceValue {
                    size: 8,
                    res: 0,
                    data_type: ResourceValueType::from((e.flags >> 8) as u8),
                    data: e.data,
                },
                _ => return None,
            };
            if value.data_type != ResourceValueType::String {
                return None;
            }
            let name = table.value_to_string(value);
            let format = match Path::new(&name).extension()?.to_str()? {
                "png" => ImageFormat::Png,
                "webp" => ImageFormat::WebP,
                _ => return None,
            };
            Some((config.get_orientation_touchscreen_density().2, name, format))
        })
        .max_by_key(|(density, _, _)| *density)?;
    decode(&entry(&mut zip, &path, 2 * MIB)?, format)
}
