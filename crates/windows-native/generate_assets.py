"""Regenerate the native software renderer's static assets from this checkout.

Run after pnpm install --frozen-lockfile, with Rust and Python 3.10+.
Python dependencies are fonttools==4.69.1 and brotli==1.2.1.
Run from the repository root. --out can point to a scratch directory.
"""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from xml.etree import ElementTree as xml

from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0
from fontTools.varLib.instancer import instantiateVariableFont

ICONS = """
adjustments-horizontal alert-circle arrow-down arrow-up-right check chevron-down
chevron-right circle-check circle-x clock copy device-desktop disc dots file-text
file-zip file folder-open folder gauge link list-check list minus moon movie
music photo player-pause-filled player-play-filled plus refresh search stack-2
stack sun table trash x
""".split()


def export_vectors(repo, tmp, output):
    tabler = repo / "node_modules/@tabler/icons-svelte-runes"
    shutil.copyfile(tabler / "LICENSE", output / "LICENSE-Tabler")
    for name in ICONS:
        source = (tabler / "dist/icons" / f"{name}.svelte").read_text()
        paths = json.loads(re.search(r"const iconNode: IconNode = (.*);", source)[1])
        svg = xml.Element("svg", xmlns="http://www.w3.org/2000/svg", width="24", height="24", viewBox="0 0 24 24")
        if not name.endswith("-filled"):
            svg.attrib.update({"fill": "none", "stroke": "black", "stroke-width": "2",
                               "stroke-linecap": "round", "stroke-linejoin": "round"})
        for sub, attrs in paths:
            xml.SubElement(svg, sub, attrs)
        (tmp / f"{name}.svg").write_text(xml.tostring(svg, encoding="unicode"))
    source = (repo / "src/lib/brand/Octopus.svelte").read_text()
    app, glyph = source.split("{#if variant === 'app'}")[1].split("{/if}")[0].split("{:else}")
    # Reserve one distinct palette entry for the painted background. The eyes stay lime.
    app = app.replace("#c6f36d", "#c6f36c", 1)
    for name, art in [("logo", app), ("octopus", glyph)]:
        (tmp / f"{name}.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">'
            + art + "</svg>"
        )
    (tmp / "main.rs").write_text(RASTER)
    (tmp / "Cargo.toml").write_text("""
[workspace]
[package]
name = "bodo-asset-export"
edition = "2021"
version = "0.1.0"
publish = false
[dependencies]
resvg = "=0.49.0"
[[bin]]
name = "bodo-asset-export"
path = "main.rs"
""")
    subprocess.run(["cargo", "run", "--release", "--quiet", "--", output], cwd=tmp, check=True)


def horizontal_kerning(font):
    # ab_glyph reads horizontal kern tables. Export basic Latin kerning from GPOS.
    cmap = font.getBestCmap()
    glyphs = [cmap[i] for i in range(32, 127) if i in cmap]
    pairs = {}
    table = font["GPOS"].table
    lookups = next(r.Feature.LookupListIndex for r in table.FeatureList.FeatureRecord if r.FeatureTag == "kern")
    for i in lookups:
        lookup = table.LookupList.Lookup[i]
        for left in glyphs:
            for right in glyphs:
                for st in lookup.SubTable:
                    if left not in st.Coverage.glyphs:
                        continue
                    if st.Format == 1:
                        row = st.PairSet[st.Coverage.glyphs.index(left)]
                        rec = next((p for p in row.PairValueRecord if p.SecondGlyph == right), None)
                        if rec is None:
                            continue
                    else:
                        a = st.ClassDef1.classDefs.get(left, 0)
                        b = st.ClassDef2.classDefs.get(right, 0)
                        rec = st.Class1Record[a].Class2Record[b]
                    kern = getattr(rec.Value1, "XAdvance", 0)
                    if kern:
                        pairs[left, right] = pairs.get((left, right), 0) + kern
                    break
    subtable = KernTable_format_0()
    subtable.version = subtable.format = 0
    subtable.coverage = 1
    subtable.kernTable = pairs
    font["kern"] = newTable("kern")
    font["kern"].version = 0
    font["kern"].kernTables = [subtable]


def export_fonts(repo, output):
    shutil.copyfile(repo / "public/licenses/OFL-Geist.txt", output / "OFL-Geist.txt")
    src = repo / "src/lib/design/fonts"
    for family, weights in [("geist", [500, 600, 700]), ("geist-mono", [600])]:
        for weight in weights:
            font = TTFont(src / f"{family}.woff2", recalcTimestamp=False)
            instantiateVariableFont(font, {"wght": weight}, inplace=True)
            base = "Geist" if family == "geist" else "Geist Mono"
            style = {500: "Medium", 600: "SemiBold", 700: "Bold"}[weight]
            full = f"{base} {style}"
            names = {1: base if weight == 700 else full, 2: "Bold" if weight == 700 else "Regular",
                     3: full, 4: full, 6: base.replace(" ", "") + "-" + style, 16: base, 17: style}
            for number, value in names.items():
                font["name"].removeNames(nameID=number)
                font["name"].setName(value, number, 3, 1, 0x409)
            font.flavor = None
            if family == "geist":
                horizontal_kerning(font)
            font.save(output / f"{family}-{weight}.ttf")


def export_themes(repo, output):
    source = json.loads((repo / "design/tokens.json").read_text())["theme"]
    result = ["// Generated from design/tokens.json.", "const THEMES: &[(&str, Palette)] = &["]

    def mix(src, bg, alpha):
        channels = zip(src, bytes.fromhex(bg[1:]))
        return "#" + "".join(f"{round(x*alpha+y*(1-alpha)):02x}" for x, y in channels)

    def solid(c, base):
        if not c.startswith("rgba"):
            return c
        r, g, b, a = map(float, c[5:-1].split(","))
        return mix([r, g, b], base, a)

    for theme in source["list"]:
        palette = theme["color"]
        keys = ("bg", "ink", "surface", "mute", "accent", "on-accent", "danger", "danger-ink")
        fields = [f'{key.replace("-", "_")}: {solid(palette[key], palette["bg"]).replace("#", "0x")}' for key in keys]

        def kind(key):
            i = source["kindHue"][key]
            base = solid(palette["surface"], palette["bg"])
            if key in theme.get("kinds", {}):
                return theme["kinds"][key]
            if i < 0:
                return mix(bytes.fromhex(palette["ink"][1:]), base, .1)
            return solid(theme["hues"][i], base)

        order = ("video", "disk", "data", "audio", "document", "archive", "image", "other")
        colors = ", ".join(kind(key).replace("#", "0x") for key in order)
        fields.extend([f"kinds: [{colors}]", "dark: " + str(theme["mode"] == "dark").lower()])
        if "wall" in theme:
            wall = theme["wall"]
            stops = ", ".join(c.replace("#", "0x") for c in wall["stops"])
            assert len(wall["stops"]) >= 2
            r, g, b, opacity = map(float, palette["surface"][5:-1].split(","))
            pane = f"0x{int(r):02x}{int(g):02x}{int(b):02x}"
            fields.append(f'wall: Some(Wall {{ angle: {wall["angle"]}, stops: &[{stops}], pane: {pane}, opacity: {round(opacity*100)} }})')
        else:
            fields.append("wall: None")
        result.append('    ("' + theme["id"] + '", Palette { ' + ", ".join(fields) + " }),")
    result.append("];")
    (output / "themes.rs").write_text("\n".join(result) + "\n")


RASTER = r'''use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{Options, Tree},
};
use std::fs;
fn main() {
    let out = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let mut files = fs::read_dir(".")
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|f| f.extension().is_some_and(|e| e == "svg"))
        .collect::<Vec<_>>();
    files.sort();
    let mut module =
        String::from("fn mask(name: &str) -> Option<(usize, &'static [u8])> {\n    match name {\n");
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let tree = Tree::from_data(&fs::read(&file).unwrap(), &Options::default()).unwrap();
        let n = match name {
            "logo" => 192,
            "octopus" => 128,
            _ => 72,
        };
        let scale = n as f32 / tree.size().width();
        let mut image = Pixmap::new(n, n).unwrap();
        resvg::render(
            &tree,
            Transform::from_scale(scale, scale),
            &mut image.as_mut(),
        );
        if name == "logo" {
            // Compact indexed pixels for the non-antialiased pixel art. Keep edge opacity.
            let mut entries = vec![];
            let mut data = vec![];
            for p in image.data().chunks_exact(4) {
                let p = u32::from_be_bytes(p.try_into().unwrap());
                let ix = entries.iter().position(|v| *v == p).unwrap_or_else(|| {
                    entries.push(p);
                    entries.len() - 1
                });
                data.push(u8::try_from(ix).unwrap());
            }
            fs::write(out.join("mark"), data).unwrap();
            fs::write(
                out.join("palette"),
                entries
                    .into_iter()
                    .flat_map(u32::to_be_bytes)
                    .collect::<Vec<u8>>(),
            )
            .unwrap();
        } else {
            let data = image
                .data()
                .chunks_exact(4)
                .map(|c| c[3])
                .collect::<Vec<_>>();
            assert!(data.iter().any(|e| *e > 0), "{name}");
            fs::write(out.join(name), data).unwrap();
            module.push_str(&format!(
                "        \"{name}\" => Some(({n}, include_bytes!(\"{name}\"))),\n"
            ));
        }
    }
    module.push_str("        _ => None,\n    }\n}\n");
    fs::write(out.join("icons.rs"), module).unwrap();
}
'''


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()
    repo = args.repo.resolve()
    destination = (args.out or repo / "crates/windows-native/src/draw_assets").resolve()
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        export_vectors(repo, Path(tmp), destination)
    export_fonts(repo, destination)
    export_themes(repo, destination)
