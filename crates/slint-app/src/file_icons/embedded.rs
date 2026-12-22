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
    let mut zip = ZipArchive::new(BufReader::new(file)).ok()?;
    let id = icon_id(&entry(&mut zip, "AndroidManifest.xml", MIB)?)?;
    let table = entry(&mut zip, "resources.arsc", 8 * MIB)?;
    let (path, format) = icon_path(&table, id)?;
    decode(&entry(&mut zip, &path, 2 * MIB)?, format)
}

// A small APK can unpack to resources that name one long string thousands of
// times or point a million entries at the same list. Read the few values the
// icon needs in place, and never build a tree or copy the rest.
const STRING_POOL: u16 = 0x0001;
const START_ELEMENT: u16 = 0x0102;
const RESOURCE_IDS: u16 = 0x0180;
const PACKAGE: u16 = 0x0200;
const TYPE: u16 = 0x0201;

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..)?
        .first_chunk::<2>()
        .map(|bytes| u16::from_le_bytes(*bytes))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..)?
        .first_chunk::<4>()
        .map(|bytes| u32::from_le_bytes(*bytes))
}

/// One number of a packed list.
fn number(list: &[u8], index: u32) -> Option<u32> {
    u32_at(list, (index as usize).checked_mul(4)?)
}

struct Chunk<'a> {
    kind: u16,
    /// Everything, including the header.
    data: &'a [u8],
    /// What follows the header.
    body: &'a [u8],
}

/// Walk neighboring chunks. One with an impossible size ends the walk.
fn chunks(mut data: &[u8]) -> impl Iterator<Item = Chunk<'_>> {
    std::iter::from_fn(move || {
        let kind = u16_at(data, 0)?;
        let header = usize::from(u16_at(data, 2)?);
        let (chunk, rest) = data.split_at_checked(u32_at(data, 4)? as usize)?;
        let body = chunk.get(header..).filter(|_| header >= 8)?;
        data = rest;
        Some(Chunk {
            kind,
            data: chunk,
            body,
        })
    })
}

/// The chunks inside a whole file, after its own header.
fn contents(file: &[u8]) -> Option<impl Iterator<Item = Chunk<'_>>> {
    Some(chunks(file.get(usize::from(u16_at(file, 2)?)..)?))
}

struct Strings<'a> {
    offsets: &'a [u8],
    data: &'a [u8],
    utf8: bool,
}

impl<'a> Strings<'a> {
    fn new(chunk: &Chunk<'a>) -> Option<Self> {
        Some(Self {
            offsets: chunk.body,
            data: chunk.data.get(u32_at(chunk.data, 20)? as usize..)?,
            utf8: u32_at(chunk.data, 16)? & 0x100 != 0,
        })
    }

    fn encoded(&self, index: u32) -> Option<&'a [u8]> {
        let text = self.data.get(number(self.offsets, index)? as usize..)?;
        let (start, length) = if self.utf8 {
            let size = |at: usize| {
                let first = usize::from(*text.get(at)?);
                if first & 0x80 == 0 {
                    return Some((at + 1, first));
                }
                Some((
                    at + 2,
                    ((first & 0x7f) << 8) | usize::from(*text.get(at + 1)?),
                ))
            };
            // The number of characters comes before the number of bytes.
            size(size(0)?.0)?
        } else {
            let first = usize::from(u16_at(text, 0)?);
            if first & 0x8000 == 0 {
                (2, first * 2)
            } else {
                let units = ((first & 0x7fff) << 16) | usize::from(u16_at(text, 2)?);
                (4, units * 2)
            }
        };
        text.get(start..)?.get(..length)
    }

    fn is(&self, index: u32, name: &str) -> bool {
        self.encoded(index).is_some_and(|text| {
            if self.utf8 {
                text == name.as_bytes()
            } else {
                text.len() == name.len() * 2
                    && text
                        .chunks_exact(2)
                        .zip(name.bytes())
                        .all(|(unit, byte)| unit == [byte, 0])
            }
        })
    }

    fn path(&self, index: u32) -> Option<String> {
        let text = self.encoded(index).filter(|text| text.len() <= 1024)?;
        if self.utf8 {
            return std::str::from_utf8(text).ok().map(str::to_owned);
        }
        let units: Vec<_> = text
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        String::from_utf16(&units).ok()
    }
}

/// The resource that the manifest names as the application's icon.
fn icon_id(manifest: &[u8]) -> Option<u32> {
    const ICON: u32 = 0x0101_0002;
    let mut strings = None;
    let mut ids: &[u8] = &[];
    for chunk in contents(manifest)? {
        match chunk.kind {
            STRING_POOL => strings = strings.or(Strings::new(&chunk)),
            RESOURCE_IDS => ids = chunk.body,
            START_ELEMENT => {
                let strings = strings.as_ref()?;
                let element = chunk.body;
                if !strings.is(u32_at(element, 4)?, "application") {
                    continue;
                }
                let start = usize::from(u16_at(element, 8)?);
                let size = usize::from(u16_at(element, 10)?);
                let count = usize::from(u16_at(element, 12)?);
                let icon = (0..count)
                    .filter_map(|i| element.get(start + i * size..))
                    .find(|attribute| {
                        let Some(name) = u32_at(attribute, 4) else {
                            return false;
                        };
                        match number(ids, name) {
                            // Optimized APKs drop the names of system attributes.
                            Some(id) if id >> 24 == 1 => id == ICON,
                            _ => strings.is(name, "icon"),
                        }
                    })?;
                // Only a reference leads to the resource table.
                return matches!(icon.get(15)?, 1 | 7).then_some(u32_at(icon, 16)?);
            }
            _ => (),
        }
    }
    None
}

/// Follow the manifest's exact resource ID, including in optimized APKs
/// with opaque filenames. Prefer the densest bitmap over adaptive XML.
fn icon_path(table: &[u8], id: u32) -> Option<(String, ImageFormat)> {
    let mut parts = contents(table)?;
    let strings = Strings::new(&parts.find(|part| part.kind == STRING_POOL)?)?;
    let package = parts
        .find(|part| part.kind == PACKAGE && u32_at(part.data, 8).is_some_and(|p| p == id >> 24))?;
    let (_, path, format) = chunks(package.body)
        .filter_map(|part| {
            let (density, index) = string_value(&part, id)?;
            let path = strings.path(index)?;
            let format = match Path::new(&path).extension()?.to_str()? {
                "png" => ImageFormat::Png,
                "webp" => ImageFormat::WebP,
                _ => return None,
            };
            Some((density, path, format))
        })
        .max_by_key(|(density, _, _)| *density)?;
    Some((path, format))
}

/// The screen density of one configuration and the string it holds for this ID.
fn string_value(part: &Chunk, id: u32) -> Option<(u16, u32)> {
    let data = part.data;
    if part.kind != TYPE || u32::from(*data.get(8)?) != (id >> 16) & 0xff {
        return None;
    }
    let flags = *data.get(9)?;
    let count = u32_at(data, 12)?;
    let item = id as u16;
    let offset = if flags & 1 != 0 {
        // Sparse lists hold pairs of an ID and an offset.
        let pair = part
            .body
            .chunks_exact(4)
            .take(count as usize)
            .find(|pair| u16_at(pair, 0) == Some(item))?;
        short_offset(u16_at(pair, 2)?)?
    } else if u32::from(item) >= count {
        return None;
    } else if flags & 2 != 0 {
        short_offset(u16_at(part.body, usize::from(item) * 2)?)?
    } else {
        // A missing entry has the highest offset, which lies outside the file.
        number(part.body, u32::from(item))?
    };
    let entries = data.get(u32_at(data, 16)? as usize..)?;
    let value = entries.get(offset as usize..)?;
    let flags = u16_at(value, 2)?;
    let (kind, index) = if flags & 1 != 0 {
        // A list of values, never a file.
        return None;
    } else if flags & 8 != 0 {
        ((flags >> 8) as u8, u32_at(value, 4)?)
    } else {
        (*value.get(11)?, u32_at(value, 12)?)
    };
    (kind == 3).then_some((u16_at(data, 34)?, index))
}

fn short_offset(value: u16) -> Option<u32> {
    (value != u16::MAX).then_some(u32::from(value) * 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ID: u32 = 0x7f02_0001;
    const ICON: u32 = 0x0101_0002;

    fn chunk(kind: u16, header: &[u32], body: &[u8]) -> Vec<u8> {
        let header: Vec<u8> = header.iter().flat_map(|n| n.to_le_bytes()).collect();
        let size = 8 + header.len() + body.len();
        let mut data: Vec<u8> = Vec::with_capacity(size);
        data.extend(kind.to_le_bytes());
        data.extend((header.len() as u16 + 8).to_le_bytes());
        data.extend((size as u32).to_le_bytes());
        data.extend(header);
        data.extend_from_slice(body);
        data
    }

    fn pool(strings: &[&str], utf8: bool) -> Vec<u8> {
        let mut offsets: Vec<u8> = vec![];
        let mut data: Vec<u8> = vec![];
        for text in strings {
            offsets.extend((data.len() as u32).to_le_bytes());
            let units: Vec<u16> = text.encode_utf16().collect();
            if utf8 {
                for length in [units.len(), text.len()] {
                    if length > 0x7f {
                        data.push(0x80 | (length >> 8) as u8);
                    }
                    data.push(length as u8);
                }
                data.extend(text.bytes());
                data.push(0);
            } else {
                if units.len() > 0x7fff {
                    data.extend((0x8000_u16 | (units.len() >> 16) as u16).to_le_bytes());
                }
                data.extend((units.len() as u16).to_le_bytes());
                data.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
                data.extend([0, 0]);
            }
        }
        data.resize(data.len().next_multiple_of(4), 0);
        let count = strings.len() as u32;
        let flags = if utf8 { 0x100 } else { 0 };
        let start = 28 + offsets.len() as u32;
        offsets.extend(data);
        chunk(STRING_POOL, &[count, 0, flags, start, 0], &offsets)
    }

    fn element(name: u32, attributes: &[(u32, u8, u32)]) -> Vec<u8> {
        let mut body: Vec<u8> = vec![0xff; 4];
        body.extend(name.to_le_bytes());
        for value in [0x14, 0x14, attributes.len() as u16, 0, 0, 0] {
            body.extend(value.to_le_bytes());
        }
        for (name, kind, data) in attributes {
            body.extend([0xff; 4]);
            body.extend(name.to_le_bytes());
            body.extend([0xff; 4]);
            body.extend([8, 0, 0, *kind]);
            body.extend(data.to_le_bytes());
        }
        chunk(START_ELEMENT, &[1, u32::MAX], &body)
    }

    fn manifest(strings: &[&str], utf8: bool, ids: &[u32], elements: &[Vec<u8>]) -> Vec<u8> {
        let ids: Vec<u8> = ids.iter().flat_map(|id| id.to_le_bytes()).collect();
        let mut body = pool(strings, utf8);
        body.extend(chunk(RESOURCE_IDS, &[], &ids));
        body.extend(elements.concat());
        chunk(0x0003, &[], &body)
    }

    fn drawables(density: u32, flags: u8, index: &[u8], entries: &[u8]) -> Vec<u8> {
        let count = index.len() / if flags & 2 != 0 { 2 } else { 4 };
        let start = 48 + index.len();
        let header = [
            2 | (u32::from(flags) << 8),
            count as u32,
            start as u32,
            28,
            0,
            0,
            density << 16,
            0,
            0,
            0,
        ];
        chunk(TYPE, &header, &[index, entries].concat())
    }

    fn table(paths: &[&str], utf8: bool, types: &[Vec<u8>]) -> Vec<u8> {
        let mut header: Vec<u32> = vec![0x7f];
        header.extend([0; 64]);
        header.extend([288, 0, 0, 0, 0]);
        let mut body = pool(&["mipmap", "drawable"], utf8);
        body.extend(pool(&["icon"], utf8));
        body.extend(types.concat());
        let mut contents = pool(paths, utf8);
        contents.extend(chunk(PACKAGE, &header, &body));
        chunk(0x0002, &[1], &contents)
    }

    fn file_entry(path: u8) -> Vec<u8> {
        vec![8, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 3, path, 0, 0, 0]
    }

    fn compact_entry(path: u8) -> Vec<u8> {
        vec![0, 0, 8, 3, path, 0, 0, 0]
    }

    // The icon is the second drawable and the first one is missing.
    const INDEX: [u8; 8] = [0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0];

    #[test]
    fn densest_bitmap_is_found_in_every_layout() {
        let long = format!("res/{}.png", "b".repeat(200));
        let paths = ["res/a.png", long.as_str(), "res/c.xml"];
        for utf8 in [false, true] {
            for (flags, index) in [
                (0, &INDEX[..]),
                (1, &[1, 0, 0, 0][..]),
                (2, &[0xff, 0xff, 0, 0][..]),
            ] {
                for entry in [file_entry as fn(u8) -> Vec<u8>, compact_entry] {
                    let types = [
                        drawables(640, flags, index, &entry(1)),
                        drawables(160, flags, index, &entry(0)),
                        drawables(0xfffe, flags, index, &entry(2)),
                    ];
                    let table = table(&paths, utf8, &types);
                    assert_eq!(
                        icon_path(&table, ID),
                        Some((long.clone(), ImageFormat::Png)),
                        "{utf8} {flags}"
                    );
                    assert_eq!(icon_path(&table, ID - 1), None);
                    assert_eq!(icon_path(&table, ID + 1), None);
                    assert_eq!(icon_path(&table, 0x7f01_0001), None);
                    assert_eq!(icon_path(&table, 0x0102_0001), None);
                }
            }
        }
    }

    #[test]
    fn manifest_icon_is_found_by_name_or_system_id() {
        for utf8 in [false, true] {
            for (name, ids) in [("", &[ICON][..]), ("icon", &[ICON][..0])] {
                let strings = [name, "manifest", "application", "activity"];
                let elements = |kind| {
                    [
                        element(1, &[(3, 1, 9)]),
                        element(2, &[(3, 1, 9), (0, kind, ID)]),
                        element(3, &[(0, 1, 9)]),
                    ]
                };
                let find = |kind| icon_id(&manifest(&strings, utf8, ids, &elements(kind)));
                assert_eq!(find(1), Some(ID));
                assert_eq!(find(3), None);
            }
        }
    }

    #[test]
    fn repeated_names_and_shared_lists_stay_small() {
        let long = "a".repeat(250_000);
        let strings = ["icon", "manifest", "application", long.as_str()];
        let mut elements = vec![element(1, &[])];
        elements.resize(14_000, element(3, &[]));
        elements.push(element(2, &[(0, 1, ID)]));
        let manifest = manifest(&strings, false, &[ICON], &elements);
        assert!(manifest.len() as u64 <= MIB);

        let maps = 300_000_u32;
        let mut list: Vec<u8> = vec![16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        list.extend(maps.to_le_bytes());
        list.resize(list.len() + maps as usize * 12, 0);
        let table = table(
            &["res/icon.png"],
            true,
            &[
                drawables(160, 0, &vec![0; 4_000_000], &list),
                drawables(640, 0, &INDEX, &file_entry(0)),
            ],
        );
        assert!(table.len() as u64 <= 8 * MIB);

        let mut png = Cursor::new(Vec::<u8>::new());
        RgbaImage::new(4, 6)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo.apk");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, data) in [
            ("AndroidManifest.xml", manifest.as_slice()),
            ("resources.arsc", table.as_slice()),
            ("res/icon.png", png.get_ref().as_slice()),
        ] {
            let stored = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file(name, stored).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        assert_eq!(read(&path).unwrap().dimensions(), (4, 6));
    }

    #[test]
    fn damaged_resources_have_no_icon() {
        let strings = ["icon", "manifest", "application"];
        let elements = [element(1, &[]), element(2, &[(0, 1, ID)])];
        let manifest = manifest(&strings, true, &[ICON], &elements);
        let table = table(
            &["res/icon.png"],
            true,
            &[drawables(640, 0, &INDEX, &file_entry(0))],
        );
        assert_eq!(icon_id(&manifest), Some(ID));
        assert!(icon_path(&table, ID).is_some());
        for end in 0..manifest.len() {
            assert_eq!(icon_id(&manifest[..end]), None);
        }
        for end in 0..table.len() {
            assert_eq!(icon_path(&table[..end], ID), None);
        }
        // Any other damage may hide the icon but has to end the walk.
        for value in [0, 0x7f, 0xff] {
            for at in 0..manifest.len() {
                let mut damaged = manifest.clone();
                damaged[at] = value;
                let _ = icon_id(&damaged);
            }
            for at in 0..table.len() {
                let mut damaged = table.clone();
                damaged[at] = value;
                let _ = icon_path(&damaged, ID);
            }
        }
    }
}
