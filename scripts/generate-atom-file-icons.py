#!/usr/bin/env python3
"""Import only the icon theme and its SVGs from the pinned Atom Material VSIX."""

import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import posixpath
import re
import xml.etree.ElementTree as ET
import zipfile


ROOT = Path(__file__).resolve().parent.parent
VERSION = "2.0.1"
SHA256 = "e7a000e1850f16d1e1cbf65d8c40231096834ef187c57fa68f2f82f159cf8bbd"
SOURCE = (
    "https://marketplace.visualstudio.com/_apis/public/gallery/publishers/"
    f"AtomMaterial/vsextensions/a-file-icon-vscode/{VERSION}/vspackage"
)
OUTPUT = ROOT / "assets/atom-material-icons"


def read_svg(archive, theme_path, definition):
    path = posixpath.normpath(posixpath.join(posixpath.dirname(theme_path), definition["iconPath"]))
    if not path.startswith(("extension/dist/files/", "extension/dist/folders/", "extension/dist/foldersOpen/")) or not path.endswith(".svg"):
        raise ValueError(f"Unexpected icon path: {path}")
    try:
        data = archive.read(path)
    except KeyError:
        # The upstream pack references a few SVGs that it does not ship.
        return None
    root = ET.fromstring(data)
    if root.tag != "{http://www.w3.org/2000/svg}svg":
        raise ValueError(f"Invalid SVG: {path}")
    for node in root.iter():
        if node.tag.rsplit("}", 1)[-1] in {"script", "foreignObject"}:
            raise ValueError(f"Unsupported SVG element in {path}")
        for attribute, value in node.attrib.items():
            if attribute.rsplit("}", 1)[-1] == "href" and not value.startswith(("#", "data:image/")):
                raise ValueError(f"External SVG resource in {path}")

    # GPUI renders embedded SVGs at twice their intrinsic size. Use 24 px
    # here for a 48 px raster, keeping the original vector coordinates.
    def resize(match):
        attributes = re.sub(rb"""\s+(?:width|height)=("[^"]*"|'[^']*')""", b"", match[1])
        if root.get("viewBox") is None:
            width = root.attrib["width"].removesuffix("px")
            height = root.attrib["height"].removesuffix("px")
            attributes += f' viewBox="0 0 {width} {height}"'.encode()
        return b'<svg' + attributes + b' width="24" height="24">'

    data, count = re.subn(rb"<svg(\s[^>]*)>", resize, data, count=1)
    if count != 1:
        raise ValueError(f"Missing SVG root in {path}")
    return data


def import_theme(archive):
    package = json.loads(archive.read("extension/package.json"))
    assert (package["version"], package["license"]) == (VERSION, "MIT")
    theme_path = "extension/" + package["contributes"]["iconThemes"][0]["path"].removeprefix("./")
    theme = json.loads(archive.read(theme_path))
    mapping = {
        "file_names": "fileNames",
        "extensions": "fileExtensions",
        "folders": "folderNames",
        "expanded_folders": "folderNamesExpanded",
    }
    defaults = {key: theme[source] for key, source in {
        "file": "file", "folder": "folder", "expanded_folder": "folderExpanded",
    }.items()}
    # Preserve associations for formats Superfile supports and common variants
    # that the upstream pack does not cover by name.
    for name, icon in {".env": "envs", "dockerfile": "docker"}.items():
        theme["fileNames"].setdefault(name, icon)
    for extension, icon in {"pages": "word", "numbers": "excel", "opml": "xml"}.items():
        theme["fileExtensions"].setdefault(extension, icon)
    used = set(defaults.values()) | {"docker", "envs", "githubActions"}
    for key in mapping.values():
        used.update(theme[key].values())
        used.update(theme["light"].get(key, {}).values())

    index = {}
    images = bytearray()
    for icon in sorted(used):
        if not re.fullmatch(r"[A-Za-z0-9_.-]+", icon):
            raise ValueError(f"Invalid icon name: {icon}")
        image = read_svg(archive, theme_path, theme["iconDefinitions"][icon])
        if image is None:
            continue
        index[icon] = [len(images), len(image)]
        images.extend(image)
    assert all(icon in index for icon in [*defaults.values(), "docker", "envs", "githubActions"])

    for key, source in mapping.items():
        entries = {}
        light = theme["light"].get(source, {})
        for name, icon in theme[source].items():
            light_icon = light.get(name, icon)
            if icon not in index and light_icon not in index:
                continue
            if icon not in index:
                icon = light_icon
            entries[name.lower()] = [icon, light_icon if light_icon in index else icon]
        defaults[key] = entries
    defaults["assets"] = index
    defaults["source"] = SOURCE
    defaults["sha256"] = SHA256
    return images, defaults, archive.read("extension/LICENSE.md")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("vsix", type=Path)
    raw = parser.parse_args().vsix.read_bytes()
    if raw.startswith(b"\x1f\x8b"):
        raw = gzip.decompress(raw)
    if hashlib.sha256(raw).hexdigest() != SHA256:
        raise ValueError("Unexpected upstream VSIX checksum")
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        images, manifest, license_text = import_theme(archive)
    OUTPUT.mkdir(parents=True, exist_ok=True)
    (OUTPUT / "icons.svgpack").write_bytes(images)
    (OUTPUT / "manifest.json").write_text(format_manifest(manifest), encoding="utf-8", newline="\n")
    (OUTPUT / "LICENSE").write_bytes(license_text)
    print(f"Packed {len(manifest['assets'])} Atom Material SVGs ({len(images):,} bytes)")


def format_manifest(manifest):
    fields = []
    for key, value in sorted(manifest.items()):
        if isinstance(value, dict):
            entries = ",\n".join(
                f"    {json.dumps(name)}: {json.dumps(pair)}"
                for name, pair in sorted(value.items())
            )
            fields.append(f"  {json.dumps(key)}: {{\n{entries}\n  }}")
        else:
            fields.append(f"  {json.dumps(key)}: {json.dumps(value)}")
    return "{\n" + ",\n".join(fields) + "\n}\n"


if __name__ == "__main__":
    main()
