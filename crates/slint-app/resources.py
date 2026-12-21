"""Compile the existing Flow design files into Slint imports in Cargo's OUT_DIR."""
import json
import re
import sys
from html import escape
from pathlib import Path

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

repo = Path(__file__).resolve().parents[2]
out = Path(sys.argv[1])
tokens = json.loads((repo / "design/tokens.json").read_text(encoding="utf-8"))
lines = ['import { Palette } from "std-widgets.slint";']

# Slint doesn't expose CSS font-variant-numeric. For numeric labels, map
# digits to the same glyphs selected by Geist's OpenType tnum feature.
for face, family, weights in (("geist", "Geist", [400, 500, 600, 700]),
                              ("geist", "Geist Tabular", [500, 600]),
                              ("geist-mono", "Geist Mono", [600])):
    for weight in weights:
        name = f"{family.lower().replace(' ', '-')}-{weight}.ttf"
        font = TTFont(repo / f"src/lib/design/fonts/{face}.woff2", recalcTimestamp=False)
        instantiateVariableFont(font, {"wght": weight}, inplace=True)
        font.flavor = None
        if family == "Geist Tabular":
            gsub = font["GSUB"].table
            tnum = next(f.Feature for f in gsub.FeatureList.FeatureRecord if f.FeatureTag == "tnum")
            variants = {glyph: variant for i in tnum.LookupListIndex
                        for table in gsub.LookupList.Lookup[i].SubTable
                        for glyph, variant in table.mapping.items()}
            for table in font["cmap"].tables:
                if table.isUnicode():
                    for digit in range(ord("0"), ord("9") + 1):
                        if table.cmap.get(digit) in variants:
                            table.cmap[digit] = variants[table.cmap[digit]]
        style = {400: "Regular", 500: "Medium", 600: "SemiBold", 700: "Bold"}[weight]
        full = f"{family} {style}"
        for key, value in {1: family, 2: style, 3: full, 4: full, 6: full.replace(" ", ""),
                           16: family, 17: style}.items():
            font["name"].removeNames(nameID=key)
            font["name"].setName(value, key, 3, 1, 0x409)
        font.save(out / name)
        lines.append(f'import "{name}";')

# Read the exact path data of the installed Tabler version used by Svelte.
lines.append("export global Icons {")
outlines = []
exports = (repo / "src/lib/icons.ts").read_text(encoding="utf-8")
for alias, icon in re.findall(r"export \{ default as Icon(\w+) \} from '.*?/icons/([\w-]+)'", exports):
    source = repo / f"node_modules/@tabler/icons-svelte-runes/dist/icons/{icon}.svelte"
    data = source.read_text(encoding="utf-8")
    nodes = json.loads(re.search(r"const iconNode: IconNode = (.*);", data)[1])
    style = 'fill="black" stroke="none"' if icon.endswith("-filled") else 'fill="none" stroke="black" stroke-width="2"'
    svg = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" {style} stroke-linecap="round" stroke-linejoin="round">']
    for tag, props in nodes:
        attrs = " ".join(f'{k}="{escape(str(v))}"' for k, v in props.items())
        svg.append(f"<{tag} {attrs}/>")
    (out / f"{icon}.svg").write_text("".join(svg) + "</svg>", encoding="utf-8")
    key = re.sub("([a-z])([A-Z])", r"\1-\2", alias).lower()
    lines.append(f'out property <image> {key}: @image-url("{icon}.svg");')
    # Keep the same Tabler geometry for glyphs that animate their stroke.
    # Each independent path must start at an absolute point to join safely.
    if not icon.endswith("-filled") and all(
            tag == "path" and set(props) == {"d"} and props["d"].startswith("M")
            for tag, props in nodes):
        commands = " ".join(props["d"] for _, props in nodes)
        outlines.append(f"out property <string> {key}: {json.dumps(commands)};")
# A single alpha mask keeps the stripe angle identical across CPU and GPU renderers.
# CSS repeating-linear-gradient(135deg, ink 0 6px, transparent 6px 12px).
for key, band, step, height in [("stripes", 6, 12, 72), ("small-stripes", 4, 7, 10)]:
    pitch = step * 2 ** 0.5
    distance = band * 2 ** 0.5
    lines_svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="{height}">']
    for i in range(1 + int((1024 + height) / pitch)):
        lines_svg.append(f'<path d="M{i*pitch} 0h{distance}l-{height} {height}h-{distance}z"/>')
    (out / f"{key}.svg").write_text("".join(lines_svg) + "</svg>", encoding="utf-8")
    lines.append(f'out property <image> {key}: @image-url("{key}.svg");')
lines.append("}")

def rgba(value):
    if value.startswith("#"):
        return bytes.fromhex(value[1:]) + b"\xff"
    r, g, b, a = value[5:-1].split(",")
    return bytes([int(r), int(g), int(b), round(255 * float(a))])

def color(value):
    return "#" + rgba(value).hex()

def mix(a, b, ratio):
    a, b = rgba(a), rgba(b)
    x, y = a[3] * ratio, b[3] * (1 - ratio)
    channels = [round((i * x + j * y) / (x + y)) for i, j in zip(a[:3], b[:3])]
    return "#" + bytes(channels + [round(x + y)]).hex()

def wall_fill(ink, bg, layer=False):
    # Pre-composite the CSS 6% fill only where the background is solid.
    # Chromium blends directly in 8-bit premultiplied channels. Its separate
    # backdrop layer rounds both channels before compositing.
    alpha = round(.06 * 255)
    def channel(i, b):
        base = round(b * (255 - alpha) / 255) if layer else (b * (256 - alpha)) >> 8
        return min(255, base + round(i * alpha / 255))
    return "#" + bytes(channel(i, b) for i, b in zip(rgba(ink)[:3], rgba(bg)[:3])).hex()

glass = re.search(r"blur\((\d+)px\)", tokens["glass"]["blur"])[1]
themes = tokens["theme"]["list"]
brand = json.loads((repo / "design/brand/palette.json").read_text(encoding="utf-8"))
selection = tokens["theme"]["selection"]
kinds = tokens["theme"]["kindHue"]
fields = list(themes[0]["color"]) + ["chrome", "on-chrome", "secondary", "tint", "wall-fill", "bar-fill"]
fields += ["brand", "selection", "selection-secondary"]
fields += ["settings-paper", "settings-surface"]
fields += ["k-" + kind for kind in kinds]
# Shared scales come from the same tokens as CSS. Native-only roles cover
# touch targets, denser desktop controls and the tabular face built above.
native = tokens["native"]


def scale(name, values, kind="length", unit="px"):
    lines.append(f"export global {name} {{")
    for role, value in values.items():
        lines.append(f"out property <{kind}> {role}: {value}{unit};")
    lines.append("}")


steps = ("hair", "xs", "sm", "md", "lg", "xl", "panel", "wide", "block", "hero")
if len(steps) != len(tokens["space"]):
    raise ValueError("Name every Flow spacing step before changing the scale")
space = {**dict(zip(steps, tokens["space"])), **native["space"]}
scale("Space", space)
scale("TypeScale", {**{role: spec["size"] for role, spec in tokens["type"].items() if "size" in spec},
                    "headline": tokens["type"]["display"]["mac"]["size"], **native["type"]})
scale("Weight", {"normal": tokens["type"]["body"]["weight"], "medium": tokens["type"]["meta"]["weight"],
                 "strong": tokens["type"]["body-strong"]["weight"], **native["weight"]}, "int", "")
scale("Tracking", native["tracking"])
scale("Radius", {**{role: tokens["radius"][role] for role in ("xs", "sm", "md", "lg", "xl")},
                 "panel": tokens["radius"]["2xl"], **native["radius"]})
scale("Size", native["size"])
scale("IconSize", native["icon"])
scale("Paint", native["paint"], "color", "")
scale("Face", {"body": '"Geist"', "tabular": '"Geist Tabular"'}, "string", "")

# Projection and drag selection run outside the Slint event loop. Keep their
# row and section bounds in sync with the same values used by the renderer.
metrics = {role: native["size"][role] for role in ("file-row", "transfer", "phone-transfer", "action", "chip")}
metrics.update({"row-gap": space["sm"], "header-gap": space["compact"],
                "section-gap": space["section-wide"], "phone-section-gap": space["section"]})
(out / "list_metrics.rs").write_text(
    "".join(f"pub const {role.upper().replace('-', '_')}: f32 = {value}f32;\n"
            for role, value in metrics.items()), encoding="utf-8")

lines += ["export global Outlines {", *outlines, "}"]
lines.append("export struct ThemeColors {")
lines.extend(f"{f}: color," for f in fields)
lines.append("}")
lines.append("export struct Theme { name: string, key: string, dark: bool, mono: bool, partner: int, wall: brush, glass: length, colors: ThemeColors }")
lines += ["export global Flow {", "out property <[Theme]> themes: ["]
ids = [t["id"] for t in themes]
for i, theme in enumerate(themes):
    dark = theme["mode"] == "dark"
    palette = theme["color"]
    ink, bg = palette["ink"], palette["bg"]
    wall = theme.get("wall")
    gradient = f'@linear-gradient({wall["angle"]}deg, {", ".join(wall["stops"])})' if wall else bg
    attrs = {k: color(v) for k, v in palette.items()}
    attrs.update({"name": json.dumps(theme["name"]), "key": json.dumps(theme["id"]),
                  "dark": str(dark).lower(), "mono": str(theme["group"] == "mono").lower(),
                  "partner": ids.index(tokens["theme"]["pairs"].get(theme["id"], theme["id"])),
                  "glass": f"{glass}px" if theme.get("glass") else "0px",
                  "wall": gradient, "wall-fill": wall_fill(ink, bg), "bar-fill": wall_fill(ink, bg, True), "chrome": mix(ink, bg, .14) if dark else ink,
                  "on-chrome": ink if dark else bg,
                  "secondary": mix(ink, bg, tokens["theme"]["secondaryInk"]),
                  "brand": color(brand[theme["id"]]),
                  "selection": f'({attrs["accent"]}).with-alpha({selection["opacity"]})',
                  "selection-secondary": mix(ink, bg, selection["secondaryInk"]),
                  "tint": mix(palette["danger"], palette["surface"], .14)})
    # Resolve these roles before interpolation. Picking a new role partway
    # through a dark or glass transition would briefly show the wrong color.
    attrs["settings-paper"] = attrs["sheet"] if dark and not theme.get("glass") else attrs["bg"]
    attrs["settings-surface"] = f'({attrs["ink"]}).with-alpha(0.06)' if dark else attrs["surface"]
    for kind, index in kinds.items():
        fallback = (color(theme["hues"][index]) if index >= 0 and index < len(theme["hues"])
                    else mix(ink, palette["surface"], .10) if index < 0 else color(palette["surface"]))
        attrs["k-" + kind] = theme.get("kinds", {}).get(kind, fallback)
    attrs["colors"] = "{" + ", ".join(f"{f}: {attrs.pop(f)}" for f in fields) + "}"
    lines.append("{" + ", ".join(f"{key}: {value}" for key, value in attrs.items()) + "},")
lines += ["];", "in-out property <int> choice;", 'in-out property <string> appearance: "auto";',
          "out property <bool> system-dark: Palette.color-scheme == ColorScheme.dark;",
          'private property <bool> dark: appearance == "auto" ? system-dark : appearance == "dark";',
          "out property <int> index: themes[choice].dark == dark ? choice : themes[choice].partner;",
          "out property <Theme> theme: themes[index];",
          "in-out property <ThemeColors> t: theme.colors;",
          "out property <color> fill: t.ink.with-alpha(0.06);",
          "out property <color> wall-fill: theme.glass > 0px ? fill : t.wall-fill;",
          "out property <color> hover: t.ink.with-alpha(0.11);",
          "out property <color> line: t.ink.with-alpha(0.09);",
          "in-out property <bool> reduced;", "in-out property <bool> keyboard;",
          "in-out property <bool> phone;"]
# Older checkouts predate the named fade, toggle, modal and toast tokens.
for key, ms in {"fade": 150, "toggle": 160, "modal": 200, **tokens["duration"], **native["duration"]}.items():
    lines.append(f'out property <duration> {key.replace("_", "-")}: {ms}ms;')
lines += ["}", "export global Curves {"]
for key, curve in {"toast": "cubic-bezier(0.25, 0.1, 0.25, 1)", **tokens["ease"]}.items():
    lines.append(f"out property <easing> ease-{key}: Easing.{curve};")
for key, value in tokens["gesture"].items():
    lines.append(f'out property <float> {key.replace("_", "-")}: {value};')
lines.append("}")
# Globals cannot own animations. A single window-level component animates
# the colors and the exposed window background on the same timeline.
# Reading static metadata through the animated struct would
# invalidate SVG sources, glass layers and layout on every frame of a fade.
lines += ["export component ThemeTransition {",
          "in property <bool> immediate;",
          "out property <brush> wall: Flow.theme.wall;"]
for field in fields:
    lines.append(f"private property <color> paint-{field}: Flow.theme.colors.{field};")
lines.append("animate wall, " + ", ".join("paint-" + f for f in fields)
             + " { enabled: !root.immediate; duration: Flow.fade; easing: Easing.ease-in-out; }")
lines.append("private property <ThemeColors> painted: {")
lines.extend(f"{f}: paint-{f}," for f in fields)
lines += ["};", "init => { Flow.t = self.painted; }",
          "changed painted => { Flow.t = self.painted; }", "}"]
(out / "flow.slint").write_text("\n".join(lines), encoding="utf-8")
